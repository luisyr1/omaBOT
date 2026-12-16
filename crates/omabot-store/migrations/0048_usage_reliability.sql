-- NULL identifica las filas anteriores a esta migración sin reescribirlas.
ALTER TABLE engine_usage ADD COLUMN unverified INTEGER;
