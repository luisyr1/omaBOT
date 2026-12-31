//! Alta transaccional del equipo inicial y recibos de repetición.

use omabot_proto::{Bot, BotId, BotSpec, Event, InitialTeamBot, InitialTeamMember, PermissionRule};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{Result, Store, StoreError};

const MAX_RECEIPTS: usize = 128;

fn fingerprint(requested: &[InitialTeamMember]) -> Result<String> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(requested)?)
    ))
}

fn receipt_key(id: Uuid) -> String {
    format!("initial_team.request.{id}")
}

fn pending_key(id: BotId) -> String {
    format!("initial_team.identity.{id}")
}

impl Store {
    pub fn initial_team_receipt(
        &self,
        id: Uuid,
        requested: &[InitialTeamMember],
    ) -> Result<Option<Vec<InitialTeamBot>>> {
        self.get_setting(&receipt_key(id))?
            .map(|json| {
                let (saved, members): (serde_json::Value, Vec<InitialTeamBot>) =
                    serde_json::from_str(&json)?;
                let matches = if let Some(hash) = saved.as_str() {
                    hash == fingerprint(requested)?
                } else {
                    // Recibos de las primeras versiones, con el cuerpo íntegro.
                    serde_json::from_value::<Vec<InitialTeamMember>>(saved)? == requested
                };
                if !matches {
                    return Err(StoreError::Conflict(
                        "una petición de equipo inicial con ese identificador y otro contenido"
                            .into(),
                    ));
                }
                Ok(members)
            })
            .transpose()
    }

    /// La transacción incluye el canal directo, los permisos y el recibo.
    /// Los eventos se publican al completar la identidad.
    pub fn create_initial_team(
        &self,
        id: Uuid,
        requested: &[InitialTeamMember],
        specs: Vec<(BotSpec, Vec<PermissionRule>)>,
    ) -> Result<Vec<InitialTeamBot>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if let Some(members) = self.initial_team_receipt(id, requested)? {
            return Ok(members);
        }
        let count = crate::count(
            &self.conn,
            "SELECT COUNT(*) FROM daemon_settings WHERE key GLOB 'initial_team.request.*'",
        )?;
        if count >= MAX_RECEIPTS {
            return Err(StoreError::Conflict(
                "se alcanzó el cupo de peticiones del equipo inicial".into(),
            ));
        }
        let existing = self.list_bots_by_filter("deleted_at_ms IS NULL")?;
        let mut members = Vec::with_capacity(specs.len());
        for (spec, rules) in specs {
            let (bot, created) =
                if let Some(bot) = existing.iter().find(|bot| bot.template == spec.template) {
                    (bot.clone(), false)
                } else {
                    let (bot, _) = self.insert_bot_with_channel(&spec)?;
                    if !rules.is_empty() {
                        self.set_bot_permissions(bot.id, &rules)?;
                    }
                    self.put_setting(&pending_key(bot.id), &Uuid::now_v7().to_string())?;
                    (bot, true)
                };
            members.push(InitialTeamBot {
                template: spec.template.unwrap_or_default(),
                bot_id: bot.id,
                name: bot.name,
                created,
            });
        }
        self.put_setting(
            &receipt_key(id),
            &serde_json::to_string(&(fingerprint(requested)?, &members))?,
        )?;
        tx.commit()?;
        Ok(members)
    }

    pub fn initial_team_identity_pending(&self, id: BotId) -> Result<bool> {
        Ok(self.get_setting(&pending_key(id))?.is_some())
    }

    pub fn pending_initial_team_bot(&self, id: BotId) -> Result<Option<(Bot, String)>> {
        let Some(marker) = self.get_setting(&pending_key(id))? else {
            return Ok(None);
        };
        Ok(self.get_bot_including_pending(id)?.map(|bot| (bot, marker)))
    }

    pub fn list_pending_initial_team_bots(&self) -> Result<Vec<Bot>> {
        self.list_bots_by_filter(
            "deleted_at_ms IS NULL AND EXISTS (
                SELECT 1 FROM daemon_settings WHERE key = 'initial_team.identity.' || bots.id
            )",
        )
    }

    pub fn publish_initial_team_bot(&self, id: BotId) -> Result<Vec<(i64, Event)>> {
        self.publish_initial_team_bot_with(id, || {})
    }

    fn publish_initial_team_bot_with(
        &self,
        id: BotId,
        after_read: impl FnOnce(),
    ) -> Result<Vec<(i64, Event)>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let Some((bot, _)) = self.pending_initial_team_bot(id)? else {
            return Ok(Vec::new());
        };
        after_read();
        self.finish_initial_team_identity(id)?;
        let channel = bot
            .channel_id
            .map(|id| self.find_channel(&id.to_string()))
            .transpose()?
            .flatten()
            .ok_or_else(|| StoreError::Conflict("falta el canal del equipo inicial".into()))?;
        let events = [Event::ChannelCreated { channel }, Event::BotCreated { bot }]
            .into_iter()
            .map(|event| Ok((self.append_event(&event)?, event)))
            .collect::<Result<_>>()?;
        tx.commit()?;
        Ok(events)
    }

    pub(super) fn finish_initial_team_identity(&self, id: BotId) -> Result<()> {
        self.conn.execute(
            "DELETE FROM daemon_settings WHERE key = ?1",
            [pending_key(id)],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_reserves_the_writer_before_reading_the_pending_bot() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let requested = vec![InitialTeamMember {
            template: "writer".into(),
            name: None,
            engine: None,
            model: None,
        }];
        let members = store
            .create_initial_team(
                Uuid::now_v7(),
                &requested,
                vec![(
                    BotSpec {
                        template: Some("writer".into()),
                        ..BotSpec::new("Escritora")
                    },
                    vec![],
                )],
            )
            .unwrap();
        let bot_id = members[0].bot_id;
        let writer = rusqlite::Connection::open(dir.path().join(crate::DB_FILE)).unwrap();
        writer.busy_timeout(std::time::Duration::ZERO).unwrap();
        let mut competing_write = None;
        let events = store
            .publish_initial_team_bot_with(bot_id, || {
                competing_write = Some(writer.execute(
                    "INSERT INTO approval_loss_days (day) VALUES ('2000-01-01')",
                    [],
                ));
            })
            .unwrap();
        assert!(matches!(
            competing_write.unwrap(),
            Err(rusqlite::Error::SqliteFailure(code, _))
                if code.code == rusqlite::ErrorCode::DatabaseBusy
        ));
        assert!(matches!(
            &events[..],
            [
                (_, Event::ChannelCreated { .. }),
                (_, Event::BotCreated { .. })
            ]
        ));
        assert!(!store.initial_team_identity_pending(bot_id).unwrap());
        let seq = store.last_event_seq().unwrap();
        assert!(store.publish_initial_team_bot(bot_id).unwrap().is_empty());
        assert_eq!(store.last_event_seq().unwrap(), seq);
    }

    #[test]
    fn pending_team_snapshot_cannot_be_upgraded_after_another_writer_commits() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let requested = vec![InitialTeamMember {
            template: "writer".into(),
            name: None,
            engine: None,
            model: None,
        }];
        let members = store
            .create_initial_team(
                Uuid::now_v7(),
                &requested,
                vec![(
                    BotSpec {
                        template: Some("writer".into()),
                        ..BotSpec::new("Escritora")
                    },
                    vec![],
                )],
            )
            .unwrap();
        let bot_id = members[0].bot_id;
        let writer = store.approval_writer().unwrap().unwrap();
        let tx = store.conn.unchecked_transaction().unwrap();
        assert!(store.pending_initial_team_bot(bot_id).unwrap().is_some());
        writer.lose_day("2000-01-01").unwrap();
        let error = store.finish_initial_team_identity(bot_id).unwrap_err();
        assert!(matches!(
            error,
            StoreError::Sqlite(rusqlite::Error::SqliteFailure(code, _))
                if code.extended_code == rusqlite::ffi::SQLITE_BUSY_SNAPSHOT
        ));
        drop(tx);
        assert!(store.initial_team_identity_pending(bot_id).unwrap());
    }

    #[test]
    fn receipt_quota_keeps_replays_after_deleting_a_pending_bot() {
        let store = Store::open_in_memory().unwrap();
        let requested = vec![InitialTeamMember {
            template: "writer".into(),
            name: None,
            engine: None,
            model: None,
        }];
        let create = |id| {
            store.create_initial_team(
                id,
                &requested,
                vec![(
                    BotSpec {
                        template: Some("writer".into()),
                        ..BotSpec::new("Escritora")
                    },
                    vec![],
                )],
            )
        };
        let first = Uuid::now_v7();
        let original = create(first).unwrap();
        let bot = original[0].bot_id;
        assert!(store.initial_team_identity_pending(bot).unwrap());
        for _ in 1..MAX_RECEIPTS {
            let reused = create(Uuid::now_v7()).unwrap();
            assert!(!reused[0].created);
        }
        assert!(store.delete_bot(bot).unwrap());
        assert!(!store.initial_team_identity_pending(bot).unwrap());
        assert!(matches!(
            create(Uuid::now_v7()),
            Err(StoreError::Conflict(_))
        ));
        assert_eq!(create(first).unwrap(), original);
        assert_eq!(store.count_bots().unwrap(), 0);
    }

    #[test]
    fn errors_in_any_database_step_rollback_the_team_and_allow_retry() {
        let steps = [
            "INSERT ON bots",
            "INSERT ON channels",
            "UPDATE OF channel_id ON bots",
            "UPDATE OF permissions ON bots",
            "INSERT ON daemon_settings WHEN NEW.key LIKE 'initial_team.identity.%'",
            "INSERT ON daemon_settings WHEN NEW.key LIKE 'initial_team.request.%'",
        ];
        for step in steps {
            let store = Store::open_in_memory().unwrap();
            store
                .conn
                .execute_batch(&format!(
                    "CREATE TRIGGER cut BEFORE {step} BEGIN SELECT RAISE(ABORT, 'corte'); END;"
                ))
                .unwrap();
            let id = Uuid::now_v7();
            let members = vec![InitialTeamMember {
                template: "writer".into(),
                name: None,
                engine: None,
                model: None,
            }];
            let create = || {
                store.create_initial_team(
                    id,
                    &members,
                    vec![(
                        BotSpec {
                            template: Some("writer".into()),
                            ..BotSpec::new("Escritora")
                        },
                        vec![PermissionRule::new(
                            omabot_proto::PermissionEffect::Allow,
                            "Read",
                            "worktree:*",
                        )],
                    )],
                )
            };
            assert!(create().is_err(), "{step}");
            assert!(store.initial_team_receipt(id, &members).unwrap().is_none());
            assert_eq!(store.count_bots().unwrap(), 0);
            assert_eq!(
                super::super::count(&store.conn, "SELECT COUNT(*) FROM channels").unwrap(),
                0
            );
            assert_eq!(store.last_event_seq().unwrap(), 0);
            store.conn.execute_batch("DROP TRIGGER cut").unwrap();
            let members = create().unwrap();
            assert!(members[0].created);
            assert_eq!(store.list_pending_initial_team_bots().unwrap().len(), 1);
            assert_eq!(store.count_bots().unwrap(), 0);
            assert!(store.list_bots().unwrap().is_empty());
            assert!(store.list_channels().unwrap().is_empty());
            assert!(store.unread_counts().unwrap().is_empty());
            assert_eq!(
                store
                    .publish_initial_team_bot(members[0].bot_id)
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(store.count_bots().unwrap(), 1);
            assert_eq!(store.list_channels().unwrap().len(), 1);
        }
    }
}
