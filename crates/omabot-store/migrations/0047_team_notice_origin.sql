-- Un reintento conserva el silencio de un aviso automático, incluso tras reiniciar.
ALTER TABLE messages ADD COLUMN team_notice INTEGER NOT NULL DEFAULT 0 CHECK (team_notice IN (0, 1));
