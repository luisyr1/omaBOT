-- Lo que había leído de fuera quien escribió un mensaje o corrió un turno (#1665): lo hereda
-- el turno que responde a ese mensaje, el que lo retoma tras un reinicio y el que lo lee como
-- conversación reciente. `read` es opaco para el store (un conjunto de bits del daemon).
CREATE TABLE readings (
    id TEXT PRIMARY KEY,
    read INTEGER NOT NULL,
    why TEXT,
    at_ms INTEGER NOT NULL
);
