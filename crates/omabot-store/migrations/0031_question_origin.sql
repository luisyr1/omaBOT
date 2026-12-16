-- Origen del turno que hizo la pregunta (#342): `person`, `routine`, `event`…, para que la
-- tarjeta de aprobación diga quién la lanzó. Nulo en las anteriores y fuera de un turno.
ALTER TABLE questions ADD COLUMN origin TEXT;
