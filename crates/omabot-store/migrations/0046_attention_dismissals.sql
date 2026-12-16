-- Elementos de la bandeja que la persona ha quitado a mano (#537): «Hecho, quitar» de un PR
-- listo. La clave es la del elemento (`pr_ready:<tarea>:<cabecera>`), así que un commit nuevo
-- es una clave nueva y vuelve a aparecer.
CREATE TABLE attention_dismissals (
    key TEXT PRIMARY KEY,
    dismissed_at_ms INTEGER NOT NULL
);
