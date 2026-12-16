//! Alta del equipo inicial desde el socket de cliente, sin turnos de bienvenida.

use std::collections::HashSet;

#[cfg(target_os = "linux")]
use omabot_proto::{BOT_FILE_AGENTS, BOT_FILE_SOUL};
use omabot_proto::{BotId, BotSpec, BotVersionSource, ErrorCode, InitialTeamMember, Reply};
use uuid::Uuid;

use super::{Failure, Hub, Published, bad, lock, not_found, trimmed};

const MAX_MEMBERS: usize = 32;

#[cfg(target_os = "linux")]
mod identity_files;

pub(super) fn initial_team_supported() -> bool {
    #[cfg(target_os = "linux")]
    {
        identity_files::openat2_supported()
    }
    #[cfg(not(target_os = "linux"))]
    false
}

impl Hub {
    pub(super) fn create_initial_team(
        &self,
        request_id: Uuid,
        requested: Vec<InitialTeamMember>,
    ) -> Result<Reply, Failure> {
        self.create_initial_team_with_support(request_id, requested, initial_team_supported())
    }

    fn create_initial_team_with_support(
        &self,
        request_id: Uuid,
        requested: Vec<InitialTeamMember>,
        supported: bool,
    ) -> Result<Reply, Failure> {
        if !supported {
            return Err(bad(
                "el alta del equipo inicial no está disponible en este sistema",
            ));
        }
        if request_id.is_nil() || requested.is_empty() || requested.len() > MAX_MEMBERS {
            return Err(bad(format!(
                "el equipo inicial requiere un UUID no nulo y entre 1 y {MAX_MEMBERS} miembros"
            )));
        }
        let _guard = lock(&self.config_lock);
        let members = if let Some(replay) =
            self.dbx(|s| s.initial_team_receipt(request_id, &requested))?
        {
            replay
        } else {
            let mut seen = HashSet::new();
            let mut specs = Vec::with_capacity(requested.len());
            for member in &requested {
                for (value, limit, field) in [
                    (&member.name, super::MAX_NAME * 4, "nombre"),
                    (&member.engine, 64, "motor"),
                ] {
                    if value
                        .as_ref()
                        .is_some_and(|s| s.len() > limit || s.chars().any(char::is_control))
                    {
                        return Err(bad(format!(
                            "{field} del equipo inicial: máximo {limit} bytes y sin caracteres de control"
                        )));
                    }
                }
                let template = crate::templates::by_id(&member.template)
                    .ok_or_else(|| not_found("no existe la plantilla del equipo inicial"))?;
                if !seen.insert(template.id.as_str()) {
                    return Err(bad("el equipo inicial no admite plantillas repetidas"));
                }
                let spec = self.validate_spec(BotSpec {
                    template: Some(template.id.clone()),
                    engine: member.engine.clone(),
                    model: member.model.clone(),
                    soul: trimmed(Some(template.soul.clone())),
                    instructions: trimmed(Some(template.instructions.clone())),
                    mascot: Some(template.mascot.clone()),
                    capabilities: template.capabilities.clone(),
                    ..BotSpec::new(member.name.as_deref().unwrap_or(&template.name))
                })?;
                let rules = super::permissions::initial_rules(&spec)?;
                specs.push((spec, rules));
            }
            self.dbx(|store| store.create_initial_team(request_id, &requested, specs))?
        };
        for member in &members {
            self.complete_initial_team_identity(member.bot_id)?;
        }
        Ok(Reply::InitialTeam {
            request_id,
            members,
        })
    }

    /// La marca se escribe con el bot. Un fallo de disco o un corte deja que el
    /// siguiente arranque o petición complete los pasos, sin pisar ficheros.
    pub(super) fn complete_initial_team_identity(&self, id: BotId) -> Result<(), Failure> {
        let Some((bot, marker)) = self.dbx(|s| s.pending_initial_team_bot(id))? else {
            return Ok(());
        };
        #[cfg(target_os = "linux")]
        let dir = self.identity.bot_dir(id);
        #[cfg(target_os = "linux")]
        let materialized = identity_files::materialize(
            &dir,
            &format!("{id}:{marker}"),
            [
                (BOT_FILE_SOUL, bot.soul.as_deref().unwrap_or_default()),
                (
                    BOT_FILE_AGENTS,
                    bot.instructions.as_deref().unwrap_or_default(),
                ),
            ],
        );
        #[cfg(not(target_os = "linux"))]
        let materialized = {
            let _ = marker;
            Err(std::io::Error::other(
                "reparación de identidad no disponible",
            ))
        };
        let [soul, instructions]: [String; 2] = materialized.map_err(|e| {
            tracing::warn!(bot = %id, "no se pudo completar su identidad: {e}");
            (
                ErrorCode::Internal,
                "no se pudo completar la identidad del equipo inicial; reintenta con el mismo identificador"
                    .into(),
            )
        })?;
        if self.dbx(|s| s.latest_bot_version(id))?.is_none() {
            let config = self.bot_config_with_text(&bot, soul, instructions)?;
            self.dbx(|s| s.insert_bot_version(id, &config, BotVersionSource::Initial, None, None))?;
        }
        self.dbx(|s| {
            for (seq, event) in s.publish_initial_team_bot(id)? {
                let _ = self.events.send(Published {
                    seq: Some(seq),
                    event,
                });
            }
            Ok(())
        })
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{fs, path::Path};

    use omabot_proto::{Bot, InitialTeamBot, Request};
    use omabot_store::Store;

    use super::*;

    fn member(template: &str) -> InitialTeamMember {
        InitialTeamMember {
            template: template.into(),
            name: None,
            engine: None,
            model: None,
        }
    }

    fn team() -> Vec<InitialTeamMember> {
        vec![member("developer"), member("writer")]
    }

    fn result(reply: Reply) -> Vec<InitialTeamBot> {
        match reply {
            Reply::InitialTeam { members, .. } => members,
            other => panic!("esperaba equipo inicial: {other:?}"),
        }
    }

    fn open(dir: &Path) -> std::sync::Arc<Hub> {
        Hub::for_tests_in(dir.to_owned(), Store::open(dir).unwrap())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_requests_with_equal_and_distinct_ids() {
        for same_id in [true, false] {
            let hub = Hub::for_tests();
            let id = Uuid::now_v7();
            let other = if same_id { id } else { Uuid::now_v7() };
            let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
            let ask = |request_id| {
                let (hub, barrier) = (hub.clone(), barrier.clone());
                tokio::spawn(async move {
                    barrier.wait().await;
                    result(
                        hub.handle(Request::CreateInitialTeam {
                            request_id,
                            members: team(),
                        })
                        .await
                        .0,
                    )
                })
            };
            let (a, b) = tokio::join!(ask(id), ask(other));
            let (a, b) = (a.unwrap(), b.unwrap());
            assert_eq!(a.len(), 2);
            assert_eq!(b.len(), 2);
            assert_eq!(a[0].created, a[1].created);
            assert_eq!(b[0].created, b[1].created);
            assert!(a[0].created || b[0].created);
            for (a, b) in a.iter().zip(&b) {
                assert_eq!(a.bot_id, b.bot_id);
                assert_eq!(a.created == b.created, same_id);
                let bot = hub.active_bot(a.bot_id).unwrap();
                let template = crate::templates::by_id(&a.template).unwrap();
                assert_eq!(bot.capabilities, template.capabilities);
                assert!(bot.channel_id.is_some());
                assert!(hub.identity.bot_dir(bot.id).join(BOT_FILE_AGENTS).is_file());
            }
            assert_eq!(hub.dbx(|s| s.count_bots()).unwrap(), 3);
            assert_eq!(hub.dbx(|s| s.list_channels()).unwrap().len(), 3);
        }
    }

    #[test]
    fn receipt_survives_restart_and_does_not_change_with_the_bot() {
        let dir = Hub::test_tempdir("equipo-inicial-");
        let id = Uuid::now_v7();
        let reply = {
            let hub = open(dir.path());
            let reply = hub.create_initial_team(id, team()).unwrap();
            let first = result(reply.clone())[0].bot_id;
            hub.dbx(|s| s.delete_bot(first)).unwrap();
            reply
        };
        let hub = open(dir.path());
        let seq = hub.dbx(|s| s.last_event_seq()).unwrap();
        assert_eq!(hub.create_initial_team(id, team()).unwrap(), reply);
        assert_eq!(hub.dbx(|s| s.count_bots()).unwrap(), 2);
        assert_eq!(hub.dbx(|s| s.last_event_seq()).unwrap(), seq);
        assert_eq!(
            hub.create_initial_team(id, vec![member("writer")])
                .unwrap_err()
                .0,
            ErrorCode::Conflict
        );
    }

    #[test]
    fn occupied_name_or_missing_template_does_not_create_half_a_team() {
        let hub = Hub::for_tests();
        let existing = hub.test_bot("Reservado", &[]);
        let mut occupied = member("writer");
        occupied.name = Some(existing.name);
        for (invalid, code) in [
            (occupied, ErrorCode::Conflict),
            (member("no-existe"), ErrorCode::NotFound),
            (member("developer"), ErrorCode::BadRequest),
        ] {
            let id = Uuid::now_v7();
            let seq = hub.dbx(|s| s.last_event_seq()).unwrap();
            assert_eq!(
                hub.create_initial_team(id, vec![member("developer"), invalid])
                    .unwrap_err()
                    .0,
                code
            );
            assert_eq!(hub.dbx(|s| s.count_bots()).unwrap(), 2);
            assert_eq!(hub.dbx(|s| s.list_channels()).unwrap().len(), 2);
            assert_eq!(hub.dbx(|s| s.last_event_seq()).unwrap(), seq);
        }
    }

    #[test]
    fn model_matches_normal_creation_and_receipt_stays_small() {
        let hub = Hub::for_tests();
        for model in ["\tmodelo".into(), "é".repeat(4096), "a\0b".into()] {
            let mut writer = member("writer");
            writer.model = Some(model.clone());
            let ordinary = hub
                .create_bot(BotSpec {
                    model: Some(model),
                    ..BotSpec::new("Creación normal")
                })
                .unwrap();
            let id = Uuid::now_v7();
            let requested = vec![writer];
            let reply = hub.create_initial_team(id, requested.clone()).unwrap();
            let created = result(reply.clone())[0].bot_id;
            assert_eq!(hub.active_bot(created).unwrap().model, ordinary.model);
            assert_eq!(hub.create_initial_team(id, requested).unwrap(), reply);
            let receipt = hub
                .dbx(|s| s.get_setting(&format!("initial_team.request.{id}")))
                .unwrap()
                .unwrap();
            assert!(receipt.len() < 512);
            hub.dbx(|s| s.delete_bot(created)).unwrap();
            hub.dbx(|s| s.delete_bot(ordinary.id)).unwrap();
        }
    }

    #[test]
    fn unsupported_environment_does_not_save_a_team_or_receipt() {
        let hub = Hub::for_tests();
        let id = Uuid::now_v7();
        let requested = team();
        let seq = hub.dbx(|s| s.last_event_seq()).unwrap();
        assert_eq!(
            hub.create_initial_team_with_support(id, requested.clone(), false)
                .unwrap_err()
                .0,
            ErrorCode::BadRequest
        );
        assert_eq!(hub.dbx(|s| s.count_bots()).unwrap(), 1);
        assert_eq!(hub.dbx(|s| s.last_event_seq()).unwrap(), seq);
        assert!(
            hub.dbx(|s| s.initial_team_receipt(id, &requested))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn reuse_does_not_touch_the_existing_bot_and_normal_creation_can_repeat_template() {
        let hub = Hub::for_tests();
        let create = |name| {
            hub.create_bot(BotSpec {
                template: Some("writer".into()),
                instructions: Some("Mis reglas".into()),
                ..BotSpec::new(name)
            })
            .unwrap()
        };
        let existing = create("Original");
        let intentional_copy = create("Otra copia");
        assert_ne!(intentional_copy.id, existing.id);
        let settings = hub.permission_rules(existing.id).unwrap();
        let mut requested = member("writer");
        requested.name = Some("Alternativo".into());
        requested.engine = Some("fake".into());
        requested.model = Some("nuevo".into());
        let reused = result(
            hub.create_initial_team(Uuid::now_v7(), vec![requested])
                .unwrap(),
        );
        assert!(!reused[0].created);
        assert_eq!(reused[0].bot_id, existing.id);
        assert_eq!(hub.active_bot(existing.id).unwrap(), existing);
        assert_eq!(hub.permission_rules(existing.id).unwrap(), settings);
        assert_eq!(
            fs::read_to_string(hub.identity.bot_dir(existing.id).join(BOT_FILE_AGENTS)).unwrap(),
            "Mis reglas"
        );
    }

    #[test]
    fn identity_version_and_completion_marker_can_be_retried() {
        for step in [
            "INSERT ON bot_versions",
            "DELETE ON daemon_settings WHEN OLD.key LIKE 'initial_team.identity.%'",
            "INSERT ON events",
        ] {
            let dir = Hub::test_tempdir("equipo-inicial-fin-");
            let hub = open(dir.path());
            let conn = rusqlite::Connection::open(dir.path().join(omabot_store::DB_FILE)).unwrap();
            conn.execute_batch(&format!(
                "CREATE TRIGGER cut BEFORE {step} BEGIN SELECT RAISE(ABORT, 'corte'); END;"
            ))
            .unwrap();
            let id = Uuid::now_v7();
            let requested = vec![member("writer")];
            let seq = hub.dbx(|s| s.last_event_seq()).unwrap();
            assert_eq!(
                hub.create_initial_team(id, requested.clone())
                    .unwrap_err()
                    .0,
                ErrorCode::Internal
            );
            let receipt = hub
                .dbx(|s| s.initial_team_receipt(id, &requested))
                .unwrap()
                .unwrap();
            let bot_id = receipt[0].bot_id;
            assert!(hub.identity.bot_dir(bot_id).join(BOT_FILE_AGENTS).is_file());
            assert!(
                hub.dbx(|s| s.initial_team_identity_pending(bot_id))
                    .unwrap()
            );
            assert_eq!(hub.dbx(|s| s.last_event_seq()).unwrap(), seq);
            conn.execute_batch("DROP TRIGGER cut").unwrap();
            assert_eq!(
                result(hub.create_initial_team(id, requested).unwrap()),
                receipt
            );
            assert!(
                !hub.dbx(|s| s.initial_team_identity_pending(bot_id))
                    .unwrap()
            );
            assert_eq!(
                hub.dbx(|s| s.list_bot_versions(bot_id, 10)).unwrap().len(),
                1
            );
        }
    }

    #[test]
    fn each_identity_step_can_be_retried_and_restart_repairs_a_partial_write() {
        for blocked in [
            "padre",
            "carpeta",
            "sin-marca",
            BOT_FILE_SOUL,
            BOT_FILE_AGENTS,
        ] {
            let dir = Hub::test_tempdir("equipo-inicial-corte-");
            let hub = open(dir.path());
            let id = Uuid::now_v7();
            let requested = vec![member("writer")];
            // Simula un corte entre el commit y la materialización de los ficheros.
            let members = hub
                .dbx(|s| {
                    s.create_initial_team(
                        id,
                        &requested,
                        vec![(
                            BotSpec {
                                template: Some("writer".into()),
                                soul: Some("Alma original".into()),
                                instructions: Some("Reglas originales".into()),
                                ..BotSpec::new("Escritora")
                            },
                            vec![],
                        )],
                    )
                })
                .unwrap();
            let team_dir = hub.identity.bot_dir(members[0].bot_id);
            let bot_id = members[0].bot_id;
            let (bot, _) = hub
                .dbx(|s| s.pending_initial_team_bot(bot_id))
                .unwrap()
                .unwrap();
            let channel_id = bot.channel_id.unwrap();
            assert!(
                hub.dbx(|s| s.find_channel(&channel_id.to_string()))
                    .unwrap()
                    .is_none()
            );
            assert_eq!(hub.active_bot(bot_id).unwrap_err().0, ErrorCode::NotFound);
            assert_eq!(
                hub.get_bot_files(bot_id).unwrap_err().0,
                ErrorCode::NotFound
            );
            assert_eq!(
                hub.put_bot_file(
                    bot_id,
                    omabot_proto::BOT_FILE_MEMORY.into(),
                    "No guardar".into()
                )
                .unwrap_err()
                .0,
                ErrorCode::NotFound
            );
            assert!(hub.bot_turn_dir(bot_id).is_err());
            assert!(!team_dir.exists());
            let outside = Hub::test_tempdir("identidad-ajena-");
            let target = outside.path().join("no-tocar");
            fs::write(&target, "Ajeno").unwrap();
            let obstruction = match blocked {
                "padre" => {
                    let parent = team_dir.parent().unwrap();
                    fs::rename(parent, dir.path().join("bots-original")).unwrap();
                    std::os::unix::fs::symlink(outside.path(), parent).unwrap();
                    parent.to_owned()
                }
                "carpeta" => {
                    std::os::unix::fs::symlink(outside.path(), &team_dir).unwrap();
                    team_dir.clone()
                }
                "sin-marca" => {
                    fs::create_dir(&team_dir).unwrap();
                    team_dir.clone()
                }
                file => {
                    let (bot, marker) = hub
                        .dbx(|s| s.pending_initial_team_bot(members[0].bot_id))
                        .unwrap()
                        .unwrap();
                    identity_files::materialize(
                        &team_dir,
                        &format!("{}:{marker}", bot.id),
                        [
                            (BOT_FILE_SOUL, "Alma original"),
                            (BOT_FILE_AGENTS, "Reglas originales"),
                        ],
                    )
                    .unwrap();
                    let path = team_dir.join(file);
                    fs::remove_file(&path).unwrap();
                    std::os::unix::fs::symlink(&target, &path).unwrap();
                    path
                }
            };
            assert_eq!(
                hub.create_initial_team(id, requested.clone())
                    .unwrap_err()
                    .0,
                ErrorCode::Internal
            );
            assert_eq!(hub.dbx(|s| s.count_bots()).unwrap(), 1);
            assert_eq!(hub.dbx(|s| s.list_channels()).unwrap().len(), 1);
            assert!(
                hub.dbx(|s| s.initial_team_identity_pending(members[0].bot_id))
                    .unwrap()
            );
            assert_eq!(fs::read_to_string(&target).unwrap(), "Ajeno");
            assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
            if blocked == "sin-marca" {
                fs::remove_dir(&obstruction).unwrap();
            } else {
                fs::remove_file(&obstruction).unwrap();
                if blocked == "padre" {
                    fs::rename(dir.path().join("bots-original"), obstruction).unwrap();
                }
            }
            if blocked == BOT_FILE_AGENTS {
                fs::write(team_dir.join(BOT_FILE_SOUL), "Alma editada").unwrap();
            }
            let hub = if blocked == "sin-marca" {
                hub
            } else {
                drop(hub);
                open(dir.path())
            };
            assert_eq!(
                result(hub.create_initial_team(id, requested).unwrap()),
                members
            );
            let bot: Bot = hub.active_bot(members[0].bot_id).unwrap();
            assert!(
                hub.dbx(|s| s.find_channel(&channel_id.to_string()))
                    .unwrap()
                    .is_some()
            );
            assert!(hub.bot_turn_dir(bot.id).is_ok());
            assert_eq!(
                fs::read_to_string(team_dir.join(BOT_FILE_AGENTS)).unwrap(),
                "Reglas originales"
            );
            assert_eq!(
                fs::read_to_string(team_dir.join(BOT_FILE_SOUL)).unwrap(),
                if blocked == BOT_FILE_AGENTS {
                    "Alma editada"
                } else {
                    "Alma original"
                }
            );
            assert!(
                !hub.dbx(|s| s.initial_team_identity_pending(bot.id))
                    .unwrap()
            );
        }
    }
}
