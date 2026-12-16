-- #general también recibe envíos directos. El historial anterior queda sin atribuir.
ALTER TABLE messages ADD COLUMN recipient_bot_id TEXT;
