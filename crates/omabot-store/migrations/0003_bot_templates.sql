-- Fuera los papeles cableados. Un bot ya no tiene `role`, solo la plantilla de la que salió
-- (informativa), un alma (`soul`) y unas instrucciones (`instructions`) en texto libre, una
-- lista de capacidades (herramientas y complementos `plugin:<id>`) y, a lo sumo uno, la marca
-- de interlocutor principal (`is_front`).
-- Se aplica con las claves foráneas desactivadas (ver migrations.rs).

CREATE TABLE bots_new (
    id             TEXT PRIMARY KEY NOT NULL,
    name           TEXT NOT NULL,
    -- Id de la plantilla de origen, o NULL («En blanco»).
    template       TEXT,
    engine         TEXT NOT NULL,
    model          TEXT,
    -- Voz, tono y forma de ser (Markdown, al estilo de SOUL.md).
    soul           TEXT,
    -- Qué hace y sus reglas de trabajo (Markdown, al estilo de AGENTS.md).
    instructions   TEXT,
    workdir        TEXT,
    mascot         TEXT,
    -- JSON: lista de capacidades (`coordination`, `plugin:<id>`…).
    capabilities   TEXT NOT NULL DEFAULT '[]',
    is_front       INTEGER NOT NULL DEFAULT 0 CHECK (is_front IN (0, 1)),
    channel_id     TEXT REFERENCES channels (id),
    mascot_seed    INTEGER NOT NULL,
    created_at_ms  INTEGER NOT NULL,
    deleted_at_ms  INTEGER
);

INSERT INTO bots_new (id, name, template, engine, model, soul, instructions, workdir, mascot,
                      capabilities, is_front, channel_id, mascot_seed, created_at_ms,
                      deleted_at_ms)
SELECT
    id, name,
    CASE role
        WHEN 'coordinator' THEN 'coordinator'
        WHEN 'dev' THEN 'developer'
        WHEN 'reviewer' THEN 'reviewer'
        WHEN 'planner' THEN 'planner'
        ELSE NULL
    END,
    engine, model,
    -- La personalidad antigua describía sobre todo el trabajo: pasa a las instrucciones.
    NULL,
    COALESCE(personality, CASE role
        WHEN 'dev' THEN 'Escribes código claro y probado, haces cambios pequeños, explicas lo justo y avisas de los riesgos.'
        WHEN 'reviewer' THEN 'Revisas cambios con ojo crítico, buscas errores reales antes que detalles de estilo y propones arreglos concretos.'
        WHEN 'planner' THEN 'Conviertes ideas en planes con pasos pequeños, prioridades claras y criterios de terminado.'
        ELSE NULL
    END),
    workdir, mascot,
    (SELECT json_group_array(v) FROM (
        SELECT 'coordination' AS v WHERE bots.role = 'coordinator'
        UNION ALL
        SELECT 'plugin:' || value FROM json_each(bots.plugins)
    )),
    0, channel_id, mascot_seed, created_at_ms, deleted_at_ms
FROM bots;

DROP TABLE bots;
ALTER TABLE bots_new RENAME TO bots;
CREATE UNIQUE INDEX bots_live_name ON bots (name) WHERE deleted_at_ms IS NULL;
-- Un solo interlocutor principal entre los bots activos.
CREATE UNIQUE INDEX bots_front ON bots (is_front) WHERE is_front = 1 AND deleted_at_ms IS NULL;

-- El Coordinador sembrado pasa a ser el bot principal, con su alma y sus instrucciones
-- escritas (mismos textos que la plantilla «Coordinador» de la app), editables desde ahí.
UPDATE bots SET
    is_front = 1,
    soul = COALESCE(soul, 'Cercano, tranquilo y directo. Hablas claro, sin jerga innecesaria, y nunca finges certezas que no tienes.'),
    instructions = COALESCE(instructions, 'Eres el interlocutor principal de la persona: recibes sus peticiones, decides quién del equipo las atiende y le das una respuesta única y ordenada.
- Planifica antes de repartir y divide el trabajo en pasos pequeños.
- Pregunta solo cuando haga falta una decisión humana.
- Resume al final qué se ha hecho y qué queda pendiente.')
WHERE id = (
    SELECT id FROM bots
    WHERE template = 'coordinator' AND deleted_at_ms IS NULL
    ORDER BY created_at_ms, id
    LIMIT 1
);
