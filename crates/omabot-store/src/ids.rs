//! Identificadores que siguen en orden aunque el reloj vaya atrasado (#1650).
//!
//! El historial, los no leídos y las listas ordenan por id, que es un UUID v7 y empieza por la
//! hora. Dentro de un proceso, `Uuid::now_v7` nunca retrocede; entre arranques, sí: con el reloj
//! atrasado, un mensaje nuevo nacería con un id anterior a los guardados, aparecería en mitad del
//! historial y contaría como leído. Al abrir la base se apunta el último id guardado y
//! [`new_id`] no da ninguno anterior. Con el reloj bien es exactamente `Uuid::now_v7`.

use std::sync::{Mutex, PoisonError};

use rusqlite::{Connection, OptionalExtension};
use uuid::{Builder, Uuid};

/// Tablas cuyo id da un orden que se ve. Con índice en `id`: se lee solo el final.
const ORDERED: [&str; 4] = ["messages", "tasks", "dispatches", "questions"];

/// El último id guardado al abrir la base, o el último que se dio por delante del reloj.
static LAST: Mutex<Uuid> = Mutex::new(Uuid::nil());

/// Un id nuevo, posterior a todos los que había en la base al abrirla. Todo id que se guarde y
/// ordene tiene que salir de aquí.
pub fn new_id() -> Uuid {
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    next(&mut last, Uuid::now_v7())
}

fn next(last: &mut Uuid, now: Uuid) -> Uuid {
    if now > *last {
        return now;
    }
    // El reloj va por detrás: se sigue desde el milisegundo siguiente al último, hasta que la
    // hora los alcance.
    let mut rest = [0; 10];
    rest.copy_from_slice(&now.as_bytes()[6..]);
    *last = Builder::from_unix_timestamp_millis(millis(*last) + 1, &rest).into_uuid();
    *last
}

/// Hace que los ids nuevos vayan detrás de `id`: uno guardado fuera de la base, como los mensajes
/// en cola. Con un id que no es v7 no hace nada.
pub fn follow(id: Uuid) {
    if is_ordered(id) {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        *last = id.max(*last);
    }
}

/// Un v7 con una hora creíble: más allá del año 6000 no dejaría sitio para seguir.
fn is_ordered(id: Uuid) -> bool {
    id.get_version_num() == 7 && id.as_bytes()[0] < 0x80
}

/// Milisegundos Unix de un UUID v7: sus 48 primeros bits.
fn millis(id: Uuid) -> u64 {
    (id.as_u128() >> 80) as u64
}

/// Apunta el último id de la base. Devuelve cuánto va el reloj por detrás de él, en ms.
pub(crate) fn start_after_stored(conn: &Connection, now_ms: i64) -> rusqlite::Result<i64> {
    let mut last = Uuid::nil();
    for table in ORDERED {
        // Lo mismo que `is_ordered`, sin leer más que el final del índice.
        let id: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT id FROM {table} WHERE id < '8' AND substr(id, 15, 1) = '7'
                     ORDER BY id DESC LIMIT 1"
                ),
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = id.and_then(|id| Uuid::parse_str(&id).ok()) {
            last = last.max(id);
        }
    }
    follow(last);
    Ok(i64::try_from(millis(last)).unwrap_or(i64::MAX) - now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(millis: u64) -> Uuid {
        Builder::from_unix_timestamp_millis(millis, &[7; 10]).into_uuid()
    }

    #[test]
    fn with_a_good_clock_nothing_changes() {
        let mut last = at(1_000);
        for ms in [1_001, 1_002, 5_000] {
            let now = at(ms);
            assert_eq!(next(&mut last, now), now);
        }
    }

    #[test]
    fn a_late_clock_never_goes_back_and_then_catches_up() {
        let stored = at(2_000_000);
        let mut last = stored;
        // La hora atrasada avanza, se corrige y sigue.
        let times = (0..5_000)
            .chain(1_999_990..2_000_010)
            .chain([2_004_000, 3_000_000]);
        let mut before = stored;
        for ms in times {
            let id = next(&mut last, at(ms));
            assert!(id > before, "{ms}: {id} no sigue a {before}");
            assert_eq!(id.get_version_num(), 7);
            before = id;
        }
        assert_eq!(millis(before), 3_000_000, "vuelve a la hora real");
    }

    #[test]
    fn only_believable_ids_count() {
        let conn = Connection::open_in_memory().unwrap();
        for table in ORDERED {
            conn.execute_batch(&format!("CREATE TABLE {table} (id TEXT PRIMARY KEY)"))
                .unwrap();
        }
        // Nada, o ids que no son v7: no adelantan nada.
        assert_eq!(start_after_stored(&conn, 5).unwrap(), -5);
        for id in [
            "mensaje",
            "00000000-0000-4000-8000-000000000000",
            "ffffffff-ffff-7fff-bfff-ffffffffffff",
        ] {
            conn.execute("INSERT INTO messages VALUES (?1)", [id])
                .unwrap();
        }
        assert_eq!(start_after_stored(&conn, 5).unwrap(), -5);
        conn.execute("INSERT INTO tasks VALUES (?1)", [at(1_000).to_string()])
            .unwrap();
        assert_eq!(start_after_stored(&conn, 400).unwrap(), 600);
    }
}
