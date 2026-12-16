-- Canales del equipo con descripción, carpeta de trabajo, miembros y archivado (#257).
-- Las instrucciones del canal no van aquí: viven en `<datos>/channels/<id>/CHANNEL.md`.

ALTER TABLE channels ADD COLUMN description TEXT;
-- Directorio de los turnos del canal (si el bot no tiene una tarea activa).
ALTER TABLE channels ADD COLUMN workdir TEXT;
-- JSON: lista ordenada de ids de bots. Vacía: todo el equipo.
ALTER TABLE channels ADD COLUMN members TEXT NOT NULL DEFAULT '[]';
-- Archivado: deja de listarse; su historial se conserva.
ALTER TABLE channels ADD COLUMN archived_at_ms INTEGER;
