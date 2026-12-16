//! Los recibos se escriben en el Store. Las lecturas largas usan una instantánea WAL.

use omabot_proto::{
    RECEIPT_GENESIS, RECEIPT_PAGE_SIZE, Receipt, ReceiptContent, ReceiptHead, ReceiptVerification,
    receipt_hash,
};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use std::time::Duration;

use crate::{Result, Store, StoreError};

fn head(conn: &Connection) -> Result<ReceiptHead> {
    Ok(conn.query_row(
        "SELECT seq, hash FROM action_receipt_head WHERE singleton = 1",
        [],
        |row| {
            Ok(ReceiptHead {
                seq: row.get(0)?,
                hash: row.get(1)?,
            })
        },
    )?)
}

/// Lector del libro persistente; no puede competir con el Store como escritor.
pub struct ReceiptReader(Connection);

impl ReceiptReader {
    /// La base en memoria solo se puede leer por su propia conexión.
    pub fn open(store: &Store) -> Result<Option<Self>> {
        store
            .conn
            .path()
            .filter(|path| !path.is_empty())
            .map(|path| {
                let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                conn.busy_timeout(Duration::from_secs(5))?;
                Ok(Self(conn))
            })
            .transpose()
    }

    pub fn page(
        &self,
        before: Option<i64>,
        after: Option<i64>,
        through: Option<i64>,
    ) -> Result<(Vec<Receipt>, ReceiptHead)> {
        page(&self.0, before, after, through)
    }

    pub fn verify(&self) -> Result<ReceiptVerification> {
        verify(&self.0)
    }
}

impl Store {
    pub fn append_receipt(&self, mut content: ReceiptContent) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let previous = head(&tx)?;
        content.seq = previous
            .seq
            .checked_add(1)
            .ok_or_else(|| StoreError::Corrupt("se agotó la secuencia de recibos".into()))?;
        let json = serde_json::to_string(&content)?;
        let digest = receipt_hash(&previous.hash, &json);
        tx.execute(
            "INSERT INTO action_receipts (seq, content, previous_hash, hash) VALUES (?1, ?2, ?3, ?4)",
            params![content.seq, json, previous.hash, digest],
        )?;
        tx.execute(
            "UPDATE action_receipt_head SET seq = ?1, hash = ?2 WHERE singleton = 1",
            params![content.seq, digest],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn receipt_page(
        &self,
        before: Option<i64>,
        after: Option<i64>,
        through: Option<i64>,
    ) -> Result<(Vec<Receipt>, ReceiptHead)> {
        page(&self.conn, before, after, through)
    }

    pub fn verify_receipts(&self) -> Result<ReceiptVerification> {
        verify(&self.conn)
    }
}

/// La cabecera y la página pertenecen a la misma instantánea SQLite.
fn page(
    conn: &Connection,
    before: Option<i64>,
    after: Option<i64>,
    through: Option<i64>,
) -> Result<(Vec<Receipt>, ReceiptHead)> {
    let tx = conn.unchecked_transaction()?;
    let head = head(&tx)?;
    let limit = RECEIPT_PAGE_SIZE as i64;
    let receipts =
        {
            let (query, cursor) = if let Some(after) = after {
                (
                    "SELECT content, previous_hash, hash FROM action_receipts
              WHERE seq > ?1 AND seq <= ?2 ORDER BY seq LIMIT ?3",
                    after,
                )
            } else {
                (
                    "SELECT content, previous_hash, hash FROM action_receipts
              WHERE seq <= ?1 AND seq <= ?2 ORDER BY seq DESC LIMIT ?3",
                    before.map_or(i64::MAX, |seq| seq.saturating_sub(1)),
                )
            };
            let mut stmt = tx.prepare(query)?;
            let mut rows = stmt.query(params![cursor, through.unwrap_or(head.seq), limit])?;
            let mut entries = Vec::new();
            while let Some(row) = rows.next()? {
                entries.push(Receipt {
                    content: serde_json::from_str(row.get_ref(0)?.as_str().map_err(|_| {
                        StoreError::Corrupt("contenido de recibo no textual".into())
                    })?)?,
                    previous_hash: row.get(1)?,
                    hash: row.get(2)?,
                });
            }
            entries
        };
    tx.commit()?;
    Ok((receipts, head))
}

fn verify(conn: &Connection) -> Result<ReceiptVerification> {
    let tx = conn.unchecked_transaction()?;
    let mut verification = ReceiptVerification {
        head: head(&tx)?,
        checked: 0,
        problem: None,
    };
    let mut previous = RECEIPT_GENESIS.to_owned();
    {
        let mut stmt = tx.prepare(
            "SELECT seq, content, previous_hash, hash FROM action_receipts ORDER BY seq",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            let json: String = row.get(1)?;
            let link: String = row.get(2)?;
            let digest: String = row.get(3)?;
            let valid_content = serde_json::from_str::<ReceiptContent>(&json)
                .ok()
                .is_some_and(|c| {
                    c.seq == seq && serde_json::to_string(&c).is_ok_and(|s| s == json)
                });
            let problem = if verification.checked.checked_add(1) != Some(seq) {
                Some(format!(
                    "Falta el recibo posterior a #{} (siguiente fila: #{seq}).",
                    verification.checked
                ))
            } else if link != previous || receipt_hash(&previous, &json) != digest || !valid_content
            {
                Some(format!(
                    "El recibo #{seq} no coincide con su contenido o su enlace."
                ))
            } else {
                None
            };
            if problem.is_some() {
                verification.problem = problem;
                break;
            }
            verification.checked = seq;
            previous = digest;
        }
    }
    if verification.problem.is_none()
        && (verification.checked != verification.head.seq || previous != verification.head.hash)
    {
        verification.problem =
            Some("El final de la cadena no coincide con la cabecera guardada.".into());
    }
    tx.commit()?;
    Ok(verification)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DB_FILE;

    fn sample() -> ReceiptContent {
        ReceiptContent {
            seq: 0,
            at_ms: 123,
            action: "aprobacion".into(),
            outcome: "permitida".into(),
            operation: None,
            bot_id: None,
            task_id: None,
            reference: None,
            pr_number: None,
            actor: None,
        }
    }

    #[test]
    fn canonical_v1_matches_an_independent_sha256_vector() {
        let store = Store::open_in_memory().unwrap();
        store.append_receipt(sample()).unwrap();
        let (rows, head) = store.receipt_page(None, None, None).unwrap();
        assert_eq!(rows[0].previous_hash, RECEIPT_GENESIS);
        assert_eq!(
            head.hash,
            "4899a346a90e235770fc3816ee708f9dbe9c1d4a5cb4900b0dec8bc3235bbe04"
        );
    }

    #[test]
    fn detects_modified_content_in_a_persistent_book() {
        let tmp = crate::tests::tmp_dir("recibos");
        let dir = tmp.path().to_path_buf();
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.schema_version().unwrap(), crate::migrations::latest());
        assert!(store.verify_receipts().unwrap().problem.is_none());
        for _ in 0..3 {
            store.append_receipt(sample()).unwrap();
        }
        drop(store);
        let store = Store::open(&dir).unwrap();
        let book = ReceiptReader::open(&store).unwrap().unwrap();
        let valid = book.verify().unwrap();
        assert_eq!(valid.checked, 3);
        assert!(valid.problem.is_none());
        let attacker = Connection::open(dir.join(DB_FILE)).unwrap();
        attacker
            .execute_batch("DROP TRIGGER action_receipts_no_update")
            .unwrap();
        attacker.execute(
            "UPDATE action_receipts SET content = replace(content, 'permitida','denegada') WHERE seq = 2",
            [],
        ).unwrap();
        let broken = book.verify().unwrap();
        assert_eq!(broken.checked, 1);
        assert!(broken.problem.unwrap().contains("#2"));
        drop((attacker, book, store));
    }

    #[test]
    fn upgrades_the_previous_book_without_rewriting_receipts() {
        let tmp = crate::tests::tmp_dir("recibos-anteriores");
        // Construye el esquema 0042 real, sin bajar user_version en una base ya migrada.
        let mut conn = Connection::open(tmp.path().join(crate::DB_FILE)).unwrap();
        crate::search::register(&conn, &Default::default()).unwrap();
        crate::migrations::apply_until(
            &mut conn,
            crate::migrations::version_with("CREATE TABLE action_receipts"),
        )
        .unwrap();
        let store = Store::raw(conn);
        store.append_receipt(sample()).unwrap();
        let original = store.receipt_page(None, None, None).unwrap();
        drop(store);

        let store = Store::open(tmp.path()).unwrap();
        assert_eq!(store.receipt_page(None, None, None).unwrap(), original);
        assert!(
            store
                .conn
                .execute("DELETE FROM action_receipts", [])
                .is_err()
        );
        assert_eq!(store.verify_receipts().unwrap().problem, None);
    }

    #[test]
    fn blocks_mutating_and_replacing_receipts_without_recursive_triggers() {
        let store = Store::open_in_memory().unwrap();
        store.append_receipt(sample()).unwrap();
        for sql in [
            "UPDATE action_receipts SET content = '{}' WHERE seq = 1",
            "DELETE FROM action_receipts WHERE seq = 1",
            "REPLACE INTO action_receipts SELECT seq, '{}', previous_hash, hash FROM action_receipts",
        ] {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }
        store.append_receipt(sample()).unwrap();
        let verification = store.verify_receipts().unwrap();
        assert_eq!(verification.problem, None);
        assert_eq!(verification.checked, 2);
    }

    #[test]
    fn detects_gaps_and_missing_tails() {
        for removed in [1, 2, 3] {
            let store = Store::open_in_memory().unwrap();
            for _ in 0..3 {
                store.append_receipt(sample()).unwrap();
            }
            store
                .conn
                .execute_batch("DROP TRIGGER action_receipts_no_delete")
                .unwrap();
            store
                .conn
                .execute("DELETE FROM action_receipts WHERE seq = ?1", [removed])
                .unwrap();
            let check = store.verify_receipts().unwrap();
            assert_eq!(check.checked, removed - 1);
            let detail = check.problem.unwrap();
            assert!(detail.contains(if removed == 3 { "final" } else { "Falta" }));
        }
    }

    #[test]
    fn paginates_in_both_directions_and_excludes_later_appends() {
        let store = Store::open_in_memory().unwrap();
        for _ in 0..=RECEIPT_PAGE_SIZE {
            store.append_receipt(sample()).unwrap();
        }
        let (first, head) = store.receipt_page(None, Some(0), None).unwrap();
        assert_eq!(first.len(), RECEIPT_PAGE_SIZE);
        assert_eq!(first[0].previous_hash, RECEIPT_GENESIS);
        assert_eq!(first[0].hash, first[1].previous_hash);
        let last = first.last().unwrap().content.seq;
        store.append_receipt(sample()).unwrap();
        let (tail, _) = store
            .receipt_page(None, Some(last), Some(head.seq))
            .unwrap();
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].hash, head.hash);

        let (recent, _) = store.receipt_page(None, None, None).unwrap();
        assert_eq!(recent[0].content.seq, head.seq + 1);
        let (older, _) = store
            .receipt_page(Some(recent.last().unwrap().content.seq), None, None)
            .unwrap();
        let seq: Vec<_> = older.into_iter().map(|r| r.content.seq).collect();
        assert_eq!(seq, [2, 1]);
    }
}
