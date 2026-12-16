-- Motores de respaldo por bot (#40).
--
-- `bots.fallback`: `FallbackConfig` en JSON (`{"engines":["codex","ollama:qwen3"],
-- "wait_for_reset":false}`). Los bots que ya existían empiezan sin respaldo, es decir, como
-- hasta ahora: ante un límite de uso, esperan al reinicio.

ALTER TABLE bots ADD COLUMN fallback TEXT NOT NULL DEFAULT '{}';
