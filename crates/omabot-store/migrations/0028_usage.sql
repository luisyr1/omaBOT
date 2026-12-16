-- Uso de los motores (#38).
--
-- Una fila por informe de uso de un motor (normalmente, una por turno): tokens de entrada (sin
-- la caché), salida y caché, coste en millonésimas de dólar **solo si el motor lo informa**
-- (NULL: desconocido, que no es gratis), duración y contexto ocupado. Los límites de la
-- persona van en `daemon_settings` (clave `usage_budgets`).

CREATE TABLE engine_usage (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    ts_ms               INTEGER NOT NULL,
    bot_id              TEXT NOT NULL,
    channel_id          TEXT,
    turn_id             TEXT,
    task_id             TEXT,
    engine              TEXT NOT NULL,
    model               TEXT,
    input_tokens        INTEGER NOT NULL DEFAULT 0,
    output_tokens       INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens   INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens  INTEGER NOT NULL DEFAULT 0,
    cost_micros         INTEGER,
    duration_ms         INTEGER,
    context_tokens      INTEGER,
    context_window      INTEGER
);
CREATE INDEX engine_usage_by_ts ON engine_usage (ts_ms);
CREATE INDEX engine_usage_by_bot ON engine_usage (bot_id, ts_ms);
