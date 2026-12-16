-- Alcance acreditado del turno fallido. NULL no concede ningún worktree.
ALTER TABLE messages ADD COLUMN retry_task_id TEXT;
