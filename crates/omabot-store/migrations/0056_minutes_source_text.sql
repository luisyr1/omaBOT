-- Guarda la fuente exacta que respalda las citas de cada versión importada.
ALTER TABLE minutes_imports ADD COLUMN source_text TEXT NOT NULL DEFAULT '';
