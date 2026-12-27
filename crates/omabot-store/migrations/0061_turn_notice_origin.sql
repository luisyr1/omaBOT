-- Origen y contaminación del turno fallido, para que «Reintentar» no los pierda (#1665).
-- NULL (avisos anteriores): no se sabe, y el reintento nace contaminado.
ALTER TABLE messages ADD COLUMN retry_origin TEXT;
