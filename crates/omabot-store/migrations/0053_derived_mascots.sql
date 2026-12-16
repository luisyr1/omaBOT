-- #119. Fija una sola vez el aspecto que lookFor mostraba sin mascota guardada.
-- Foto de prompts/templates en #544: una migración publicada no debe cambiar si
-- cambia el catálogo. kind y material son los equivalentes para clientes de #117.
WITH catalog(template, shape, style, color, eyes, gaze, accessory, kind, material) AS (
    VALUES
    ('analyst',     'octogono', 'trazo',  '#9ece6a', 'puntos',    'frente', 'none',    'pixel',  'flat'),
    ('assistant',   'flor',     'solido', '#f5a9c8', 'pastillas', 'frente', 'bow',     'pompon', 'felt'),
    ('companion',   'gota',     'mixto',  '#ff9e64', 'contento',  'frente', 'none',    'gota',   'gummy'),
    ('coordinator', 'nube',     'solido', '#7aa2f7', 'pastillas', 'frente', 'headset', 'pompon', 'felt'),
    ('developer',   'hexagono', 'mixto',  '#bb9af7', 'pastillas', 'lado',   'beanie',  'pixel',  'gummy'),
    ('home',        'arco',     'mixto',  '#e0af68', 'puntos',    'frente', 'beanie',  'mochi',  'gummy'),
    ('organizer',   'cuadrado', 'solido', '#e0af68', 'pastillas', 'frente', 'headset', 'pixel',  'felt'),
    ('planner',     'baldosa',  'solido', '#e0af68', 'puntos',    'lado',   'bow',     'pixel',  'felt'),
    ('researcher',  'circulo',  'trazo',  '#7dcfff', 'uno',       'lado',   'glasses', 'pompon', 'flat'),
    ('reviewer',    'escudo',   'solido', '#9ece6a', 'rendija',   'frente', 'glasses', 'mochi',  'felt'),
    ('tutor',       'estrella', 'solido', '#7dcfff', 'pastillas', 'frente', 'glasses', 'pompon', 'felt'),
    ('writer',      'hoja',     'solido', '#bb9af7', 'pastillas', 'lado',   'glasses', 'gota',   'felt')
)
UPDATE bots SET mascot = COALESCE(
    (SELECT json_object(
        'kind', kind, 'material', material, 'color', color, 'accessory', accessory,
        'shape', shape, 'style', style, 'eyes', eyes, 'gaze', gaze
    ) FROM catalog WHERE catalog.template = bots.template),
    -- Sin plantilla conocida: BOT_COLORS[1 + seed % 4] y EYES[(seed >>> 8) % 5].
    json_object(
        'kind', 'pompon', 'material', 'felt',
        'color', CASE (mascot_seed & 3)
            WHEN 0 THEN '#bb9af7' WHEN 1 THEN '#9ece6a' WHEN 2 THEN '#e0af68' ELSE '#f7768e' END,
        'accessory', 'none', 'shape', 'nube', 'style', 'solido',
        'eyes', CASE ((mascot_seed & 4294967295) >> 8) % 5
            WHEN 0 THEN 'pastillas' WHEN 1 THEN 'puntos' WHEN 2 THEN 'rendija'
            WHEN 3 THEN 'uno' ELSE 'contento' END,
        'gaze', 'frente'
    )
) WHERE mascot IS NULL;
