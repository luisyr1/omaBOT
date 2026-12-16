-- El libro de recibos es append-only. Los hashes siguen permitiendo detectar
-- alteraciones hechas fuera de SQLite o por quien pueda retirar estos triggers.
CREATE TRIGGER action_receipts_no_update BEFORE UPDATE ON action_receipts
BEGIN SELECT RAISE(ABORT, 'los recibos no se pueden modificar'); END;

CREATE TRIGGER action_receipts_no_delete BEFORE DELETE ON action_receipts
BEGIN SELECT RAISE(ABORT, 'los recibos no se pueden borrar'); END;

-- REPLACE puede borrar por conflicto sin ejecutar el trigger de borrado.
CREATE TRIGGER action_receipts_no_replace BEFORE INSERT ON action_receipts
WHEN EXISTS (SELECT 1 FROM action_receipts WHERE seq = NEW.seq)
BEGIN SELECT RAISE(ABORT, 'los recibos no se pueden sustituir'); END;
