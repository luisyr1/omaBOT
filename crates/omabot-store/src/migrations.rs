//! Migraciones embebidas. La posición en [`MIGRATIONS`] es la versión (`user_version`).
//! Regla: nunca editar una migración publicada; siempre añadir una nueva al final.

use std::path::Path;

use rusqlite::{Connection, TransactionBehavior};

use crate::{Result, StoreError};

#[cfg(unix)]
pub(crate) mod backups;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_bots_plugins.sql"),
    include_str!("../migrations/0003_bot_templates.sql"),
    include_str!("../migrations/0004_tasks.sql"),
    include_str!("../migrations/0005_questions.sql"),
    include_str!("../migrations/0006_attachments.sql"),
    include_str!("../migrations/0007_channels.sql"),
    include_str!("../migrations/0008_timeline.sql"),
    include_str!("../migrations/0009_channel_reply_mode.sql"),
    include_str!("../migrations/0010_profile_proposals.sql"),
    include_str!("../migrations/0011_system_messages.sql"),
    include_str!("../migrations/0012_question_expiry.sql"),
    include_str!("../migrations/0013_bot_versions.sql"),
    include_str!("../migrations/0014_pr_feedback.sql"),
    include_str!("../migrations/0015_dispatches.sql"),
    include_str!("../migrations/0016_routines.sql"),
    include_str!("../migrations/0017_diff_notes.sql"),
    include_str!("../migrations/0018_merge_approvals.sql"),
    include_str!("../migrations/0019_read_marks.sql"),
    include_str!("../migrations/0020_bot_permissions.sql"),
    include_str!("../migrations/0021_dispatch_kind.sql"),
    include_str!("../migrations/0022_rounds.sql"),
    include_str!("../migrations/0023_smarter_routines.sql"),
    include_str!("../migrations/0024_daily_briefs.sql"),
    include_str!("../migrations/0025_search.sql"),
    include_str!("../migrations/0026_skills.sql"),
    include_str!("../migrations/0027_bot_fallback.sql"),
    include_str!("../migrations/0028_usage.sql"),
    include_str!("../migrations/0029_bot_secrets.sql"),
    include_str!("../migrations/0030_memory_tidy.sql"),
    include_str!("../migrations/0031_question_origin.sql"),
    include_str!("../migrations/0032_task_stopped.sql"),
    include_str!("../migrations/0033_gateways.sql"),
    include_str!("../migrations/0034_search_skills.sql"),
    include_str!("../migrations/0035_chat_reactions_snoozes.sql"),
    include_str!("../migrations/0036_approvals_drafts.sql"),
    include_str!("../migrations/0037_routine_limits_engines_approval.sql"),
    include_str!("../migrations/0038_question_forms.sql"),
    include_str!("../migrations/0039_task_notes_report_schema.sql"),
    include_str!("../migrations/0040_bot_engine_options.sql"),
    include_str!("../migrations/0041_gateway_outbox.sql"),
    include_str!("../migrations/0042_action_receipts.sql"),
    include_str!("../migrations/0043_channel_pages.sql"),
    include_str!("../migrations/0044_guard_action_receipts.sql"),
    include_str!("../migrations/0045_timeline_rev.sql"),
    include_str!("../migrations/0046_attention_dismissals.sql"),
    include_str!("../migrations/0047_team_notice_origin.sql"),
    include_str!("../migrations/0048_usage_reliability.sql"),
    include_str!("../migrations/0049_turn_notice_task_scope.sql"),
    include_str!("../migrations/0050_approval_stats.sql"),
    include_str!("../migrations/0051_approval_loss_days.sql"),
    include_str!("../migrations/0052_message_recipient.sql"),
    include_str!("../migrations/0053_derived_mascots.sql"),
    include_str!("../migrations/0054_minutes_task_links.sql"),
    include_str!("../migrations/0055_task_failure_incidents.sql"),
    include_str!("../migrations/0056_minutes_source_text.sql"),
    include_str!("../migrations/0057_pack_installs.sql"),
    include_str!("../migrations/0058_pack_removals.sql"),
    include_str!("../migrations/0059_message_replies_to.sql"),
    include_str!("../migrations/0060_password_manager_links.sql"),
    include_str!("../migrations/0061_turn_notice_origin.sql"),
    include_str!("../migrations/0062_readings.sql"),
    include_str!("../migrations/0063_connections.sql"),
    include_str!("../migrations/0064_message_ai.sql"),
    include_str!("../migrations/0065_bot_proposal_origin.sql"),
    include_str!("../migrations/0066_work_inbox.sql"),
    include_str!("../migrations/0067_work_inbox_requests.sql"),
    include_str!("../migrations/0068_bot_designs.sql"),
];

/// Versión que deja aplicada la migración que contiene `fragment` (tests de una migración
/// concreta, que no dependen de cuántas vengan después).
#[cfg(test)]
pub(crate) fn version_with(fragment: &str) -> u32 {
    MIGRATIONS
        .iter()
        .position(|sql| sql.contains(fragment))
        .map(|i| i as u32 + 1)
        .unwrap_or_else(|| panic!("ninguna migración contiene «{fragment}»"))
}

/// Versión de esquema más reciente que conoce este binario.
pub fn latest() -> u32 {
    MIGRATIONS.len() as u32
}

pub(crate) fn backup(conn: &Connection, dir: &Path, current: u32) -> Result<()> {
    // No propagar errores de SQLite que puedan incluir datos de la copia.
    #[cfg(unix)]
    {
        backups::create(conn, dir, current).map_err(|_| StoreError::MigrationBackup(current))
    }
    #[cfg(not(unix))]
    {
        let _ = (conn, dir);
        Err(StoreError::MigrationBackup(current))
    }
}

/// Actualiza una base en disco bajo una sola reserva de escritura de SQLite.
/// `snapshot` usa otra conexión y solo lee el estado confirmado.
pub(crate) fn upgrade(
    conn: &mut Connection,
    snapshot: impl FnOnce(u32) -> Result<()>,
) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    let result = (|| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: u32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if current > latest() {
            return Err(StoreError::Corrupt(format!(
                "esquema v{current} más nuevo que este binario (v{})",
                latest()
            )));
        }
        if current < latest() {
            snapshot(current)?;
            for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
                apply_step(&tx, sql, (i + 1) as u32)?;
            }
        }
        tx.commit()?;
        Ok(())
    })();
    conn.pragma_update(None, "foreign_keys", "ON")?;
    result
}

/// Aplica en una transacción cada migración pendiente.
///
/// Las claves foráneas se desactivan mientras tanto (fuera de la transacción, que es donde
/// SQLite lo permite) para poder reconstruir tablas; antes de confirmar cada migración se
/// comprueba que no ha dejado referencias rotas.
pub fn apply(conn: &mut Connection) -> rusqlite::Result<()> {
    apply_until(conn, latest())
}

/// Como [`apply`], pero solo hasta la versión `target` (los tests de migraciones preparan
/// así una base de datos antigua).
pub(crate) fn apply_until(conn: &mut Connection, target: u32) -> rusqlite::Result<()> {
    let target = (target as usize).min(MIGRATIONS.len());
    let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current as usize >= target {
        return Ok(());
    }
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    let result = (|| {
        for (i, sql) in MIGRATIONS[..target]
            .iter()
            .enumerate()
            .skip(current as usize)
        {
            let tx = conn.transaction()?;
            apply_step(&tx, sql, (i + 1) as u32)?;
            tx.commit()?;
        }
        Ok(())
    })();
    conn.pragma_update(None, "foreign_keys", "ON")?;
    result
}

fn apply_step(conn: &Connection, sql: &str, version: u32) -> rusqlite::Result<()> {
    conn.execute_batch(sql)?;
    let broken: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
        r.get(0)
    })?;
    if broken > 0 {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            Some(format!(
                "la migración {version} deja {broken} referencias rotas"
            )),
        ));
    }
    conn.pragma_update(None, "user_version", version)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::backups::backup_name;
    use super::*;
    use proptest::{prelude::*, test_runner::RngSeed};
    use std::fs;

    #[cfg(unix)]
    fn version(conn: &Connection) -> u32 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    fn old_database(dir: &Path, previous: u32) -> Connection {
        let mut conn = Connection::open(dir.join(crate::DB_FILE)).unwrap();
        crate::search::register(&conn, &Default::default()).unwrap();
        apply_until(&mut conn, previous).unwrap();
        conn
    }

    #[test]
    fn phrase_origin_keeps_bot_proposals_and_requires_an_unambiguous_author() {
        let dir = tempfile::tempdir().unwrap();
        let old = old_database(dir.path(), 64);
        old.execute_batch(
            "INSERT INTO bots (id, name, engine, mascot_seed, created_at_ms)
             VALUES ('bot', 'Agenda', 'fake', 0, 1);
             INSERT INTO channels (id, name, created_at_ms) VALUES ('canal', 'Prueba', 1);
             INSERT INTO pending_engine_return (bot_id, channel_id, primary_engine)
             VALUES ('bot', 'canal', 'fake');
             INSERT INTO bot_proposals VALUES
             ('previa','bot','bot','motivo','{}','{}','accepted',1,2,3,4);",
        )
        .unwrap();
        drop(old);
        let upgraded = crate::Store::open(dir.path()).unwrap();
        assert_eq!(upgraded.schema_version().unwrap(), latest());
        let conn = &upgraded.conn;
        let kept: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM bot_proposals WHERE id='previa' AND proposed_by='bot'
             AND origin='bot' AND applied_version=2 AND state='accepted' AND decided_at_ms=4)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(kept);
        let primary: String = conn
            .query_row(
                "SELECT primary_engine FROM pending_engine_return WHERE bot_id='bot' AND channel_id='canal'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(primary, "fake");
        let insert = "INSERT INTO bot_proposals
            (id,bot_id,proposed_by,origin,reason,before,after,state,created_at_ms)
            VALUES ('nueva','bot',?1,'phrase','motivo','{}','{}','pending',5)";
        assert!(conn.execute(insert, ["bot"]).is_err());
        conn.execute(insert, [None::<String>]).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn upgrades_48_preserving_team_notices_and_usage_and_leaving_retry_scope_null() {
        let dir = tempfile::tempdir().unwrap();
        let mut old = old_database(dir.path(), 47);
        old.execute_batch(
            "INSERT INTO channels (id, name, created_at_ms) VALUES ('canal', 'Prueba', 1);
             INSERT INTO bots (id, name, engine, mascot_seed, created_at_ms)
             VALUES ('bot', 'Agenda', 'fake', 0, 1);
             INSERT INTO messages (id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, team_notice)
             VALUES ('auto', 'canal', 'system', NULL, 'Aviso automático', NULL, 2, 1),
                    ('normal', 'canal', 'system', NULL, 'Aviso normal', NULL, 3, 0),
                    ('fallo-auto', 'canal', 'system', 'bot', 'No respondió al automático', 'auto', 4, 0),
                    ('fallo-normal', 'canal', 'system', 'bot', 'No respondió al normal', 'normal', 5, 0);
             INSERT INTO engine_usage (ts_ms, bot_id, channel_id, engine, input_tokens, output_tokens)
             VALUES (6, 'bot', 'canal', 'codex', 120, 34);",
        ).unwrap();
        apply_until(&mut old, 48).unwrap();
        assert_eq!(version(&old), 48);
        old.execute_batch(
            "INSERT INTO engine_usage
                (ts_ms, bot_id, channel_id, engine, model, input_tokens, output_tokens, cost_micros, unverified)
             VALUES (7, 'bot', 'canal', 'fake', 'demo', 80, 21, 17, 0),
                    (8, 'bot', 'canal', 'claude', 'demo', 55, 13, NULL, 1);",
        )
        .unwrap();
        let messages = |conn: &Connection| {
            let mut query = conn.prepare(
                "SELECT id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, team_notice
                 FROM messages ORDER BY created_at_ms"
            ).unwrap();
            query
                .query_map([], |row| {
                    (0..8)
                        .map(|i| row.get::<_, rusqlite::types::Value>(i))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        let usage = |conn: &Connection| {
            let mut query = conn
                .prepare("SELECT * FROM engine_usage ORDER BY id")
                .unwrap();
            let columns = query.column_count();
            query
                .query_map([], |row| {
                    (0..columns)
                        .map(|i| row.get::<_, rusqlite::types::Value>(i))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        let before = messages(&old);
        let usage_before = usage(&old);
        assert_eq!(usage_before.len(), 3);
        drop(old);
        let upgraded = crate::Store::open(dir.path()).unwrap();
        assert_eq!(version(&upgraded.conn), latest());
        assert_eq!(version_with("ADD COLUMN retry_task_id"), 49);
        assert_eq!(messages(&upgraded.conn), before);
        assert_eq!(usage(&upgraded.conn), usage_before);
        assert_eq!(
            upgraded
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM messages WHERE retry_task_id IS NULL",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            4
        );
    }

    #[test]
    #[cfg(unix)]
    fn upgrades_from_empty_and_every_intermediate_version_with_data() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = crate::Store::open(dir.path()).unwrap();
        let backups = dir.path().join("backups");
        assert_eq!(version(&fresh.conn), latest());
        assert!(!backups.exists());
        drop(fresh);
        let reopened = crate::Store::open(dir.path()).unwrap();
        assert_eq!(version(&reopened.conn), latest());
        assert!(!backups.exists());

        for previous in 1..latest() {
            let dir = tempfile::tempdir().unwrap();
            let old = old_database(dir.path(), previous);
            old.pragma_update(None, "journal_mode", "WAL").unwrap();
            old.execute_batch(
                "INSERT INTO channels (id, name, created_at_ms) VALUES ('canal', 'Prueba', 1);
                 INSERT INTO messages (id, channel_id, author_kind, text, created_at_ms)
                 VALUES ('mensaje', 'canal', 'human', 'Texto de prueba', 1);",
            )
            .unwrap();
            // Mantener abierta la conexión para que la copia deba incluir el WAL.
            let upgraded = crate::Store::open(dir.path()).unwrap();
            let copy_path = dir.path().join("backups").join(backup_name(previous));
            let copy =
                Connection::open_with_flags(&copy_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .unwrap();
            assert_eq!(version(&copy), previous);
            assert_eq!(version(&upgraded.conn), latest());
            for conn in [&copy, &upgraded.conn] {
                let message: String = conn
                    .query_row(
                        "SELECT text FROM messages WHERE id = 'mensaje'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(message, "Texto de prueba", "versión inicial {previous}");
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(copy_path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
    }

    #[test]
    fn backup_failure_leaves_the_database_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        drop(old_database(dir.path(), 1));
        fs::write(dir.path().join("backups"), "").unwrap();
        let db_path = dir.path().join(crate::DB_FILE);
        let before = fs::read(&db_path).unwrap();
        assert!(matches!(
            crate::Store::open(dir.path()),
            Err(StoreError::MigrationBackup(1))
        ));
        assert_eq!(fs::read(db_path).unwrap(), before);
    }

    #[test]
    #[cfg(unix)]
    fn interrupted_upgrade_keeps_old_backup_and_copies_new_data() {
        let dir = tempfile::tempdir().unwrap();
        let previous = latest() - 1;
        let old = old_database(dir.path(), previous);
        backup(&old, dir.path(), previous).unwrap();
        let backups = dir.path().join("backups");
        let path = backups.join(backup_name(previous));
        let original = fs::read(&path).unwrap();
        old.execute(
            "INSERT INTO channels (id, name, created_at_ms) VALUES ('canal', 'Prueba', 1)",
            [],
        )
        .unwrap();
        drop(old);

        assert_eq!(
            version(&crate::Store::open(dir.path()).unwrap().conn),
            latest()
        );
        assert_eq!(fs::read(path).unwrap(), original);
        let recovery = Connection::open_with_flags(
            backups.join("reintento-1").join(backup_name(previous)),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert_eq!(version(&recovery), previous);
        let channel: String = recovery
            .query_row("SELECT name FROM channels WHERE id = 'canal'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(channel, "Prueba");
    }

    #[test]
    #[cfg(unix)]
    fn occupied_invalid_backup_aborts_the_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let old = old_database(dir.path(), 1);
        backup(&old, dir.path(), 1).unwrap();
        let path = dir.path().join("backups").join(backup_name(1));
        fs::write(&path, "no es sqlite").unwrap();

        assert!(matches!(
            crate::Store::open(dir.path()),
            Err(StoreError::MigrationBackup(1))
        ));
        assert_eq!(version(&old), 1);
        assert_eq!(fs::read_to_string(path).unwrap(), "no es sqlite");
    }

    #[test]
    #[cfg(unix)]
    fn another_writer_cannot_commit_between_backup_and_upgrade() {
        for mode in ["DELETE", "WAL"] {
            let dir = tempfile::tempdir().unwrap();
            let mut writer = old_database(dir.path(), 1);
            writer.pragma_update(None, "journal_mode", mode).unwrap();
            let other = Connection::open(dir.path().join(crate::DB_FILE)).unwrap();
            other.busy_timeout(std::time::Duration::ZERO).unwrap();
            let insert =
                "INSERT INTO channels (id, name, created_at_ms) VALUES ('canal', 'Prueba', 1)";

            upgrade(&mut writer, |previous| {
                assert_eq!(previous, 1);
                backup(&other, dir.path(), previous)?;
                let err = other.execute(insert, []).unwrap_err();
                assert_eq!(
                    err.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy)
                );
                assert_eq!(version(&other), previous);
                Ok(())
            })
            .unwrap();
            assert_eq!(version(&other), latest());
            assert_eq!(other.execute(insert, []).unwrap(), 1);
        }
    }

    #[test]
    #[cfg(unix)]
    fn rotation_only_removes_regular_files_with_the_exact_backup_name() {
        use std::os::unix::fs::{DirBuilderExt, symlink};

        let dir = tempfile::tempdir().unwrap();
        drop(old_database(dir.path(), latest() - 1));
        let backups = dir.path().join("backups");
        fs::DirBuilder::new().mode(0o700).create(&backups).unwrap();
        let unrelated = ["pre-migracion-01.db", "pre-migracion-1.db.old", "otra.db"];
        for name in unrelated {
            fs::write(backups.join(name), "").unwrap();
        }
        fs::create_dir(backups.join(backup_name(2))).unwrap();
        symlink("../omabot.sqlite", backups.join(backup_name(4))).unwrap();
        for previous in [1, 3, 9, 10] {
            fs::write(backups.join(backup_name(previous)), "").unwrap();
        }
        drop(crate::Store::open(dir.path()).unwrap());
        for previous in [1, 3] {
            assert!(!backups.join(backup_name(previous)).exists());
        }
        for previous in [2, 4, 9, 10, latest() - 1] {
            assert!(backups.join(backup_name(previous)).exists());
        }
        for name in unrelated {
            assert!(backups.join(name).exists());
        }
    }

    #[test]
    fn migration_number_matches_its_position() {
        // #428 y #443: dos ramas pueden publicar el mismo número aunque compile
        // y la base vacía migre sin error. Esta invariante se recorre entera.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "sql"))
            .collect();
        files.sort();
        assert_eq!(files.len(), MIGRATIONS.len());
        for (i, (path, sql)) in files.iter().zip(MIGRATIONS).enumerate() {
            let prefix = format!("{:04}_", i + 1);
            let name = path.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with(&prefix), "posición {}: {name}", i + 1);
            assert_eq!(&std::fs::read_to_string(path).unwrap(), sql, "{name}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn upgrade_freezes_only_missing_mascots_once() {
        use omabot_proto::{BotSpec, MascotLook};
        use uuid::Uuid;

        let dir = tempfile::tempdir().unwrap();
        let db = old_database(dir.path(), version_with("WITH catalog(template, shape") - 1);
        let insert = |name: &str, template: Option<&str>, seed: u32, mascot: Option<&str>| {
            let id = Uuid::now_v7();
            db.execute(
                "INSERT INTO bots (id, name, template, engine, mascot_seed, created_at_ms, mascot)
                 VALUES (?1, ?2, ?3, 'fake', ?4, 1, ?5)",
                rusqlite::params![id.to_string(), name, template, seed, mascot],
            )
            .unwrap();
            id
        };
        let writer = insert("Redactor", Some("writer"), 0, None);
        let blank = insert("En blanco", None, 1026, None);
        let unknown = insert("Otra", Some("ausente"), u32::MAX, None);
        let legacy = r##"{ "kind":"mochi","material":"gummy","color":"#9ece6a" }"##;
        let custom = insert("Elegida", Some("writer"), 0, Some(legacy));
        drop(db);

        let store = crate::Store::open(dir.path()).unwrap();
        let raw = |id: Uuid| -> String {
            store
                .conn
                .query_row(
                    "SELECT mascot FROM bots WHERE id = ?1",
                    [id.to_string()],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(raw(custom), legacy);
        let mut leaf = MascotLook::new("hoja", "solido", "#bb9af7");
        leaf.gaze = "lado".into();
        leaf.accessory = "glasses".into();
        let mut cloud = MascotLook::new("nube", "solido", "#e0af68");
        cloud.eyes = "contento".into();
        let other = MascotLook::new("nube", "solido", "#f7768e");
        for (id, expected) in [(writer, leaf), (blank, cloud), (unknown, other)] {
            // Incluye kind y material para #117 además de shape y style de #544.
            assert_eq!(raw(id), serde_json::to_string(&expected).unwrap());
            assert_eq!(store.get_bot(id).unwrap().unwrap().mascot, Some(expected));
        }

        // Restablecer sigue dejando NULL después de cerrar y volver a abrir.
        store.update_bot(blank, &BotSpec::new("En blanco")).unwrap();
        drop(store);
        let reopened = crate::Store::open(dir.path()).unwrap();
        assert_eq!(reopened.get_bot(blank).unwrap().unwrap().mascot, None);
    }

    /// #84: una base con todas las migraciones anteriores ya aplicadas (incluidas 0043, páginas
    /// de canal, y 0044, recibos protegidos) se actualiza y sus entradas de la línea de tiempo
    /// quedan con revisión 0, que sube al actualizarlas.
    #[test]
    fn timeline_rev_upgrades_a_database_with_the_previous_migrations_applied() {
        let mut conn = empty_database();
        let before = version_with("ALTER TABLE timeline ADD COLUMN rev") - 1;
        apply_until(&mut conn, before).unwrap();
        conn.execute(
            "INSERT INTO timeline (ts_ms, kind, payload) VALUES (1, 'error', '{\"kind\":\"error\",\"message\":\"x\"}')",
            [],
        )
        .unwrap();
        apply(&mut conn).unwrap();
        let rev: i64 = conn
            .query_row("SELECT rev FROM timeline", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rev, 0);
        conn.execute("UPDATE timeline SET rev = rev + 1", [])
            .unwrap();
        let rev: i64 = conn
            .query_row("SELECT rev FROM timeline", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rev, 1);
    }

    fn empty_database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::search::register(&conn, &Default::default()).unwrap();
        conn
    }

    fn schema(conn: &Connection) -> Vec<(String, Option<String>)> {
        conn.prepare("SELECT name, sql FROM sqlite_schema ORDER BY name")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 64,
            rng_seed: RngSeed::Fixed(446),
            ..ProptestConfig::default()
        })]

        // #428 y #443: desde cualquier versión publicada, saltar por una
        // versión intermedia no cambia el esquema ni el número final.
        #[test]
        fn upgrades_converge_from_any_previous_version(
            (previous, intermediate) in (1..latest(), 1..=latest())
                .prop_map(|(a, b)| (a.min(b), a.max(b))),
        ) {
            let mut first = empty_database();
            apply_until(&mut first, previous).unwrap();
            let version = |conn: &Connection| {
                conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                    .unwrap()
            };
            prop_assert_eq!(version(&first), previous);
            apply_until(&mut first, intermediate).unwrap();
            prop_assert_eq!(version(&first), intermediate);
            apply(&mut first).unwrap();
            prop_assert_eq!(version(&first), latest());

            let mut fresh = empty_database();
            apply(&mut fresh).unwrap();
            prop_assert_eq!(schema(&first), schema(&fresh));
        }
    }
}
