-- Revisión de cada entrada de la línea de tiempo (#84). Empieza en 0 y sube en 1 con cada
-- actualización (p. ej. al llegar el resultado de una herramienta). Las páginas y los eventos
-- en vivo la llevan, y el cliente se queda siempre con la mayor de cada entrada, llegue en el
-- orden que llegue.
ALTER TABLE timeline ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;
