//! Ajuste y auditoría del modo automático. La única llamada a un modelo sigue en #209.
use omabot_proto::{
    Approval, BotId, DailyApprovalStats, DispatchKind, Event, PermissionMode, PermissionRule,
    Reply, TaskState, TimelineItem, ToolSource, TurnOrigin,
};
use omabot_store::Store;
use uuid::Uuid;

use super::{Failure, Hub, TurnId, bad, now_ms};
use crate::tools::automatic_permissions::AutomaticAction;

const GLOBAL: &str = "approval_mode:global";
pub(crate) const AUTO_AUDIT: &str = "approval_automatic";
const RULE: &str = "regla";
const JUDGE: &str = "juez";
const DENIAL_LIMIT: u8 = 3;

fn key(bot: BotId) -> String {
    format!("approval_mode:bot:{bot}")
}

fn pause_key(bot: BotId) -> String {
    format!("approval_mode:pause:{bot}")
}

type Setting = (Option<PermissionMode>, Option<Uuid>);

fn setting(s: &Store, key: &str) -> omabot_store::Result<Setting> {
    s.get_setting(key)?.map_or(Ok(Setting::default()), |value| {
        Ok(serde_json::from_str(&value)?)
    })
}

fn put_mode(s: &Store, key: &str, mode: Option<PermissionMode>) -> omabot_store::Result<()> {
    s.put_setting(key, &serde_json::to_string(&(mode, Uuid::now_v7()))?)
}

fn disable(s: &Store, bot: BotId) -> omabot_store::Result<()> {
    // Invalida primero la auto-revisión explícita que pudiera estar encendida.
    s.put_setting(&super::approval_review::key(bot), "")?;
    put_mode(s, &key(bot), Some(PermissionMode::Ask))
}

fn save_pause(s: &Store, bot: BotId, reason: &str) -> omabot_store::Result<()> {
    let (_, epoch) = setting(s, &key(bot))?;
    s.put_setting(&pause_key(bot), &serde_json::to_string(&(epoch, reason))?)
}

fn current_pause(value: &str, epoch: Option<Uuid>) -> Option<String> {
    let (saved_epoch, reason): (Option<Uuid>, String) = serde_json::from_str(value).ok()?;
    (epoch.is_some() && saved_epoch == epoch && !reason.is_empty()).then_some(reason)
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Epoch(Option<Uuid>, Option<Uuid>);

pub(super) fn epoch(s: &Store, bot: BotId) -> omabot_store::Result<Option<Epoch>> {
    let (own, own_epoch) = setting(s, &key(bot))?;
    let (global, global_epoch) = setting(s, GLOBAL)?;
    Ok(
        (own.or(global).unwrap_or_default() == PermissionMode::Auto).then_some(Epoch(
            own_epoch,
            if own.is_some() { None } else { global_epoch },
        )),
    )
}

#[derive(Clone, Copy)]
pub(crate) struct AutoMode {
    pub(super) turn: TurnId,
    pub(super) epoch: Epoch,
}

impl Hub {
    pub(super) fn permission_mode_settings(
        &self,
        bot: Option<BotId>,
        change: Option<Option<PermissionMode>>,
    ) -> Result<Reply, Failure> {
        if let Some(bot) = bot {
            self.active_bot(bot)?;
        }
        let mut applied = false;
        let reply = self.dbx(|s| {
            if let Some(mode) = change {
                let key = bot.map_or_else(|| GLOBAL.to_owned(), key);
                if let Some(bot) = bot {
                    let value = serde_json::to_string(&(mode, Uuid::now_v7()))?;
                    s.put_settings(&[(&key, &value), (&pause_key(bot), "")])?;
                } else {
                    put_mode(s, &key, mode)?;
                }
                applied = true;
            }
            let global = setting(s, GLOBAL)?.0.unwrap_or_default();
            let (override_mode, own_epoch) = bot
                .map(|b| setting(s, &key(b)))
                .transpose()?
                .unwrap_or_default();
            let pause_reason = bot
                .filter(|_| override_mode.unwrap_or(global) == PermissionMode::Ask)
                .map(|b| s.get_setting(&pause_key(b)))
                .transpose()?
                .flatten()
                .and_then(|reason| current_pause(&reason, own_epoch));
            Ok(Reply::PermissionMode {
                global,
                override_mode,
                effective: override_mode.unwrap_or(global),
                pause_id: pause_reason.as_ref().and(own_epoch),
                pause_reason,
            })
        });
        if applied {
            self.approval_review.settings_changed();
        }
        reply
    }

    pub(super) fn disable_remote_automatic(&self, bot: BotId) -> Result<(), Failure> {
        self.active_bot(bot)?;
        self.dbx(|s| {
            disable(s, bot)?;
            if let Err(e) = s.put_setting(&pause_key(bot), "") {
                tracing::warn!(%bot, "no se pudo borrar el motivo de la pausa: {e}");
            }
            Ok(())
        })?;
        self.approval_review.settings_changed();
        Ok(())
    }

    pub(crate) fn automatic_mode(&self, bot: BotId) -> Option<AutoMode> {
        Some(AutoMode {
            turn: self.turn_of(bot).0?,
            epoch: self.db(|s| epoch(s, bot)).ok()??,
        })
    }

    pub(crate) fn pause_automatic(&self, bot: BotId, mode: AutoMode, reason: &str) {
        let paused = self.db(|s| {
            if epoch(s, bot)? != Some(mode.epoch) {
                return Ok(false);
            }
            disable(s, bot)?;
            if let Err(e) = save_pause(s, bot, reason) {
                tracing::warn!(%bot, "no se pudo guardar el motivo de la pausa: {e}");
            }
            Ok(true)
        });
        self.notice_automatic_pause(bot, paused, reason);
    }

    fn notice_automatic_pause(&self, bot: BotId, paused: omabot_store::Result<bool>, reason: &str) {
        match paused {
            Ok(true) => {
                self.approval_review.settings_changed();
                self.record_notice(
                    bot,
                    &format!("Permisos automáticos en pausa: {reason}. El bot vuelve a preguntar."),
                );
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(%bot, "no se pudo guardar el interruptor de emergencia: {e}"),
        }
    }

    pub(crate) fn automatic_manual_decision(&self, bot: BotId, mode: AutoMode, allowed: bool) {
        let paused = self.db(|s| {
            if epoch(s, bot)? != Some(mode.epoch) {
                return Ok(false);
            }
            let key = format!("approval_mode:denials:{bot}");
            let id = mode.epoch;
            let previous: Option<(Epoch, u8)> = s
                .get_setting(&key)?
                .and_then(|v| serde_json::from_str(&v).ok());
            let previous = previous.filter(|(e, _)| *e == id).map_or(0, |(_, n)| n);
            let count = if allowed {
                0
            } else {
                previous.saturating_add(1)
            };
            if count >= DENIAL_LIMIT {
                // Impide que entre otro permiso entre la tercera negativa y la pausa.
                disable(s, bot)?;
                if let Err(e) = save_pause(s, bot, "tres denegaciones seguidas de la persona") {
                    tracing::warn!(%bot, "no se pudo guardar el motivo de la pausa: {e}");
                }
                Ok(true)
            } else {
                s.put_setting(&key, &serde_json::to_string(&(id, count))?)?;
                Ok(false)
            }
        });
        self.notice_automatic_pause(bot, paused, "tres denegaciones seguidas de la persona");
    }

    /// Punto de decisión compartido por la regla y el juez. No permite si no se puede
    /// crear la entrada que luego controla «pregúntame esto la próxima vez».
    pub(crate) fn record_automatic(
        &self,
        bot: BotId,
        mode: AutoMode,
        approval: &Approval,
        rules: &[PermissionRule],
        action: &AutomaticAction,
        rule: &PermissionRule,
    ) -> bool {
        let (turn, task) = self.turn_of(bot);
        if turn != Some(mode.turn) {
            return false;
        }
        let ctx = self.approval_floor_ctx(bot);
        let Some(origin) = self.turn_origin(mode.turn) else {
            return false;
        };
        let delegated = match origin {
            TurnOrigin::Person => false,
            TurnOrigin::Bot if !action.use_judge && action.is_task_edit(&ctx) => true,
            _ => return false,
        };
        let work = delegated.then(|| self.delegated_work(mode.turn)).flatten();
        let scope = delegated
            .then(|| super::lock(&self.turns).get(&mode.turn)?.edit_scope.clone())
            .flatten();
        let method = if action.use_judge { JUDGE } else { RULE };
        let result = format!("{method} · {}", action.reason);
        let row = self.with_clean_origin_turn(bot, mode.turn, approval, origin, || {
            self.db(|s| {
                if epoch(s, bot)? != Some(mode.epoch)
                    || s.bot_permissions(bot)? != rules
                    || s.get_bot(bot)?.is_none()
                {
                    return Ok(None);
                }
                if delegated {
                    let Some(task) = task else { return Ok(None) };
                    let dispatch = s.open_dispatch_of_bot(bot)?;
                    if !dispatch.is_some_and(|d| {
                        d.kind == DispatchKind::Work
                            && d.task_id == task
                            && if d.dispatched_by.is_some() {
                                work == Some(d.id)
                            } else {
                                // Un intento del daemon debe identificar este turno exacto.
                                d.turn_id == turn
                            }
                    }) || !s.get_task(task)?.is_some_and(|t| {
                        t.assigned_bot_id == Some(bot)
                            && !t.state.is_terminal()
                            && t.state != TaskState::Failed
                            && t.state != TaskState::Stopped
                            && self.valid_task_worktree(&t).as_deref()
                                == ctx.task_worktree.as_deref()
                            && ctx.task_worktree.is_some()
                    }) {
                        return Ok(None);
                    }
                }
                if !action.still_safe(&ctx)
                    || (delegated && !scope.as_ref().is_some_and(|s| s.only_engine_and_bridge()))
                {
                    return Ok(None);
                }
                let at = now_ms();
                let item = TimelineItem::Tool {
                    tool: AUTO_AUDIT.into(),
                    source: ToolSource::Omabot,
                    args: rule.pattern(),
                    result: Some(result),
                    is_error: false,
                    duration_ms: None,
                };
                s.insert_timeline(at, Some(bot), task, turn, &item)
                    .map(Some)
            })
        });
        if let Some(Ok(Some(entry))) = row {
            self.emit(Event::TimelineEntry { entry });
            true
        } else {
            false
        }
    }

    pub(super) fn ask_after_automatic(&self, id: i64) -> Result<Reply, Failure> {
        let entry = self
            .dbx(|s| s.get_timeline_entry(id))?
            .ok_or_else(|| bad("ya no existe esta aprobación automática"))?;
        let TimelineItem::Tool {
            tool,
            source: ToolSource::Omabot,
            args,
            is_error: false,
            result: Some(_),
            ..
        } = entry.item
        else {
            return Err(bad("la entrada no es una aprobación automática"));
        };
        if tool != AUTO_AUDIT {
            return Err(bad("la entrada no es una aprobación automática"));
        }
        let bot = entry
            .bot_id
            .ok_or_else(|| bad("falta el bot de la aprobación"))?;
        let mut rule = PermissionRule::parse(omabot_proto::PermissionEffect::Ask, &args)
            .map_err(|e| bad(e.to_string()))?;
        if rule.scope.is_empty() || !rule.is_exact() {
            return Err(bad("esta aprobación no representa una acción exacta"));
        }
        rule.note = Some("Pregúntame esto la próxima vez".into());
        self.add_approval_rule(bot, rule)?;
        self.permission_rules_reply(bot)
    }

    pub(crate) fn automatic_yesterday(
        &self,
        now: i64,
    ) -> Option<omabot_proto::brief::AutomaticApprovals> {
        use omabot_proto::UsageRange;
        use omabot_proto::permissions::{EDIT_TOOLS, READ_TOOLS, ToolKind, tool_kind};
        let tz = self.usage_tz();
        let (today, _) = crate::usage::window(UsageRange::Day, now, &tz);
        let (yesterday, _) = crate::usage::window(UsageRange::Day, today - 1, &tz);
        let rows = self
            .db(|s| s.timeline_tool_since(AUTO_AUDIT, yesterday))
            .ok()?;
        let mut totals = omabot_proto::brief::AutomaticApprovals::default();
        for row in rows.into_iter().filter(|row| row.ts_ms < today) {
            if let TimelineItem::Tool {
                source: ToolSource::Omabot,
                args,
                result: Some(result),
                ..
            } = row.item
            {
                match result.split_once(" · ").map(|(kind, _)| kind) {
                    Some(RULE) => totals.rules += 1,
                    Some(JUDGE) => totals.judge += 1,
                    Some("autonomo") => totals.alone += 1,
                    _ => continue,
                }
                // `args` es el patrón exacto que guarda `record_automatic`: `Read(ruta)`.
                let tool = args.split_once('(').map_or(args.as_str(), |(tool, _)| tool);
                if READ_TOOLS.contains(&tool) {
                    totals.reads += 1;
                } else if EDIT_TOOLS.contains(&tool) {
                    totals.edits += 1;
                } else if tool_kind(tool) == ToolKind::Command {
                    totals.commands += 1;
                } else {
                    totals.other += 1;
                }
            }
        }
        Some(totals)
    }

    pub(super) fn approval_day(&self, now: i64) -> jiff::civil::Date {
        match jiff::Timestamp::from_millisecond(now) {
            Ok(ts) => ts.to_zoned_datetime(self.usage_tz()).date(),
            Err(_) => jiff::Timestamp::now()
                .to_zoned_datetime(self.usage_tz())
                .date(),
        }
    }

    pub(crate) fn approval_opening(
        &self,
        id: Uuid,
        at_ms: i64,
    ) -> omabot_store::approval_stats::ApprovalOpening {
        omabot_store::approval_stats::ApprovalOpening {
            id,
            at_ms,
            day: self.approval_day(at_ms).to_string(),
        }
    }

    pub(super) fn prune_approval_stats(&self, now: i64) {
        if let Ok(before) = self
            .approval_day(now)
            .checked_sub(jiff::Span::new().days(30))
        {
            self.approval_measurements.prune(before.to_string());
        }
    }

    pub(super) fn start_approval_stats(&self) {
        let day = self.approval_day(now_ms()).to_string();
        if self.db(|s| s.start_approval_stats(&day)).is_err() {
            tracing::warn!("no se pudo guardar el inicio del recuento de aprobaciones");
        }
    }

    /// Siete fechas locales, de la más antigua a hoy. Cada fila conserva su fecha de apertura.
    pub(crate) fn approval_stats(&self, now: i64) -> Result<Vec<DailyApprovalStats>, Failure> {
        let today = self.approval_day(now);
        let days = (0..7).rev().filter_map(|ago| {
            today
                .checked_sub(jiff::Span::new().days(ago))
                .ok()
                .map(|day| day.to_string())
        });
        let mut days: Vec<_> = days
            .map(|date| DailyApprovalStats {
                date,
                ..Default::default()
            })
            .collect();
        let Some(first) = days.first() else {
            return Ok(days);
        };
        let (started, counts, losses) = self.dbx(|s| {
            Ok((
                s.approval_stats_start()?,
                s.approval_counts(&first.date, &today.to_string())?,
                s.approval_loss_days(&first.date, &today.to_string())?,
            ))
        })?;
        for day in &mut days {
            day.has_data = started.as_ref().is_some_and(|start| &day.date >= start);
            day.incomplete = losses.contains(&day.date);
        }
        for row in counts {
            let Some(day) = days.iter_mut().find(|d| d.has_data && d.date == row.day) else {
                continue;
            };
            let n = row.count;
            let outcome = row.outcome.as_deref();
            if row.shown_to & 1 != 0 {
                day.human_received += n;
                match (row.resolver.as_deref(), outcome) {
                    (Some("coordinator"), Some("allowed")) => day.human_coordinator_allowed += n,
                    (Some("coordinator"), Some("denied")) => day.human_coordinator_denied += n,
                    (_, Some("allowed")) => day.human_allowed += n,
                    (_, Some("denied")) => day.human_denied += n,
                    (_, Some("expired")) => day.human_expired += n,
                    _ => day.human_pending += n,
                }
            } else if row.shown_to == 2 {
                day.coordinator_received += n;
                match outcome {
                    Some("allowed") => day.coordinator_allowed += n,
                    Some("denied") => day.coordinator_denied += n,
                    Some("expired") => day.coordinator_expired += n,
                    _ => day.coordinator_pending += n,
                }
            } else {
                match outcome {
                    Some("allowed") => day.automatic_allowed += n,
                    Some("denied") => day.automatic_denied += n,
                    _ => {}
                }
            }
        }
        Ok(days)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{UsageRange, brief::AutomaticApprovals};

    #[test]
    fn pause_reason_belongs_only_to_its_mode_epoch() {
        let epoch = Uuid::now_v7();
        let saved = serde_json::to_string(&(Some(epoch), "tres denegaciones")).unwrap();
        assert_eq!(
            current_pause(&saved, Some(epoch)).as_deref(),
            Some("tres denegaciones")
        );
        assert_eq!(current_pause(&saved, Some(Uuid::now_v7())), None);
        assert_eq!(current_pause(&saved, None), None);
        assert_eq!(current_pause("motivo antiguo sin época", Some(epoch)), None);
    }

    #[test]
    fn pause_survives_restart_but_remote_disable_invalidates_a_stale_reason() {
        let dir = Hub::test_tempdir("pause-restart");
        let hub = Hub::for_tests_in(dir.path().to_owned(), Store::open(dir.path()).unwrap());
        let bot = hub.test_front();
        hub.permission_mode_settings(Some(bot.id), Some(Some(PermissionMode::Auto)))
            .unwrap();
        let first_epoch = hub.db(|s| epoch(s, bot.id)).unwrap().unwrap();
        hub.pause_automatic(
            bot.id,
            AutoMode {
                turn: Uuid::now_v7(),
                epoch: first_epoch,
            },
            "motivo de prueba",
        );
        drop(hub);

        let hub = Hub::for_tests_in(dir.path().to_owned(), Store::open(dir.path()).unwrap());
        assert!(
            matches!(hub.permission_mode_settings(Some(bot.id), None).unwrap(),
            Reply::PermissionMode { effective: PermissionMode::Ask, pause_reason: Some(reason), pause_id: Some(id), .. }
            if reason == "motivo de prueba" && Some(id) == hub.db(|s| setting(s, &key(bot.id))).unwrap().1)
        );
        let previous_id = hub.db(|s| setting(s, &key(bot.id))).unwrap().1;
        hub.permission_mode_settings(Some(bot.id), Some(Some(PermissionMode::Auto)))
            .unwrap();
        let epoch = hub.db(|s| epoch(s, bot.id)).unwrap().unwrap();
        hub.pause_automatic(
            bot.id,
            AutoMode {
                turn: Uuid::now_v7(),
                epoch,
            },
            "motivo de prueba",
        );
        assert!(matches!(
            hub.permission_mode_settings(Some(bot.id), None).unwrap(),
            Reply::PermissionMode { pause_reason: Some(reason), pause_id: Some(id), .. }
                if reason == "motivo de prueba" && Some(id) != previous_id
        ));
        let conn = rusqlite::Connection::open(dir.path().join(omabot_store::DB_FILE)).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER reject_pause_clear BEFORE UPDATE ON daemon_settings \
            WHEN NEW.key LIKE 'approval_mode:pause:%' AND NEW.value = '' \
            BEGIN SELECT RAISE(FAIL, 'error de prueba'); END;",
        )
        .unwrap();
        hub.disable_remote_automatic(bot.id).unwrap();
        drop(conn);
        drop(hub);

        let hub = Hub::for_tests_in(dir.path().to_owned(), Store::open(dir.path()).unwrap());
        assert!(matches!(
            hub.permission_mode_settings(Some(bot.id), None).unwrap(),
            Reply::PermissionMode {
                effective: PermissionMode::Ask,
                pause_reason: None,
                pause_id: None,
                ..
            }
        ));
    }

    #[test]
    fn setting_change_notifies_after_commit_even_if_following_read_fails() {
        let dir = Hub::test_tempdir("mode-notification");
        let hub = Hub::for_tests_in(dir.path().to_owned(), Store::open(dir.path()).unwrap());
        let bot = hub.test_front();
        hub.permission_mode_settings(Some(bot.id), Some(Some(PermissionMode::Ask)))
            .unwrap();
        hub.db(|s| s.put_setting(GLOBAL, "[null,null]")).unwrap();
        let conn = rusqlite::Connection::open(dir.path().join(omabot_store::DB_FILE)).unwrap();
        let mut changes = hub.approval_review.subscribe_changes();
        conn.execute_batch(
            "CREATE TRIGGER reject_pause_clear BEFORE UPDATE ON daemon_settings \
            WHEN NEW.key LIKE 'approval_mode:pause:%' \
            BEGIN SELECT RAISE(FAIL, 'error de prueba'); END;",
        )
        .unwrap();
        assert!(
            hub.permission_mode_settings(Some(bot.id), Some(Some(PermissionMode::Auto)))
                .is_err()
        );
        assert!(!changes.has_changed().unwrap());
        assert!(matches!(
            hub.permission_mode_settings(Some(bot.id), None).unwrap(),
            Reply::PermissionMode {
                effective: PermissionMode::Ask,
                ..
            }
        ));
        conn.execute_batch("DROP TRIGGER reject_pause_clear; \
            CREATE TRIGGER break_read AFTER UPDATE ON daemon_settings \
            WHEN NEW.key LIKE 'approval_mode:bot:%' \
            BEGIN UPDATE daemon_settings SET value = 'json inválido' WHERE key = 'approval_mode:global'; END;").unwrap();
        assert!(
            hub.permission_mode_settings(Some(bot.id), Some(Some(PermissionMode::Auto)))
                .is_err()
        );
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        assert!(!changes.has_changed().unwrap());
        assert_eq!(
            hub.db(|s| setting(s, &key(bot.id))).unwrap().0,
            Some(PermissionMode::Auto)
        );
    }

    #[test]
    fn older_clients_can_read_a_mode_with_a_pause_reason() {
        #[derive(serde::Deserialize)]
        struct PreviousReply {
            effective: PermissionMode,
        }
        let value = serde_json::to_value(Reply::PermissionMode {
            global: PermissionMode::Auto,
            override_mode: Some(PermissionMode::Ask),
            effective: PermissionMode::Ask,
            pause_reason: Some("tres denegaciones".into()),
            pause_id: Some(Uuid::now_v7()),
        })
        .unwrap();
        let old: PreviousReply = serde_json::from_value(value).unwrap();
        assert_eq!(old.effective, PermissionMode::Ask);
    }

    #[test]
    fn approval_stats_keep_the_opening_day_and_group_by_audience() {
        use omabot_store::approval_stats::ApprovalResolver::*;
        let ms = |s: &str| s.parse::<jiff::Timestamp>().unwrap().as_millisecond();
        let store = Store::open_in_memory().unwrap();
        store.start_approval_stats("2026-03-28").unwrap();
        let hub = Hub::for_tests_owned_with(store, |_| {});
        hub.set_brief_config(omabot_proto::BriefConfig {
            tz: Some("Europe/Madrid".into()),
            ..Default::default()
        })
        .unwrap();
        let latest = ms("2026-03-30T12:00:00Z");
        let midnight = ms("2026-03-29T22:00:00Z");
        let yesterday = midnight - 1;
        let before_midnight = hub.approval_opening(Uuid::nil(), yesterday);
        let at_midnight = hub.approval_opening(Uuid::nil(), midnight);
        let opening = |at| {
            let mut opening = if at == yesterday {
                before_midnight.clone()
            } else {
                at_midnight.clone()
            };
            opening.id = Uuid::now_v7();
            opening
        };
        hub.db(|s| {
            for (at, audience, resolver, allowed) in [
                (yesterday, 1, Some(Human), true),
                (yesterday, 1, Some(Human), false),
                (yesterday, 3, Some(Coordinator), true),
                (yesterday, 3, Some(Coordinator), false),
                (yesterday, 1, Some(Expiry), false),
                (yesterday, 1, None, false),
                (yesterday, 2, Some(Coordinator), true),
                (yesterday, 2, Some(Coordinator), false),
                (yesterday, 2, Some(Expiry), false),
                (yesterday, 2, None, false),
                (midnight, 0, Some(Rule), true),
                (midnight, 0, Some(Rule), false),
                (midnight, 0, Some(Grant), true),
                (midnight, 0, Some(Grant), false),
            ] {
                let m = opening(at);
                s.open_approval(&m, audience)?;
                s.open_approval(&m, audience)?;
                if let Some(resolver) = resolver {
                    s.resolve_approval(m.id, resolver, allowed, latest)?;
                    s.resolve_approval(m.id, resolver, !allowed, latest)?;
                }
            }
            let m = opening(yesterday);
            s.open_approval(&m, 2)?;
            s.show_approval(m.id, 1)?;
            s.resolve_approval(m.id, Human, true, latest)
        })
        .unwrap();
        let days = hub.approval_stats(latest).unwrap();
        assert_eq!(days.len(), 7);
        assert!(days[..4].iter().all(|d| !d.has_data));
        assert_eq!(
            days[4],
            DailyApprovalStats {
                date: "2026-03-28".into(),
                has_data: true,
                ..Default::default()
            }
        );
        assert_eq!(
            days[5],
            DailyApprovalStats {
                date: "2026-03-29".into(),
                has_data: true,
                human_received: 7,
                human_allowed: 2,
                human_denied: 1,
                human_coordinator_allowed: 1,
                human_coordinator_denied: 1,
                human_expired: 1,
                human_pending: 1,
                coordinator_received: 4,
                coordinator_allowed: 1,
                coordinator_denied: 1,
                coordinator_expired: 1,
                coordinator_pending: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            days[6],
            DailyApprovalStats {
                date: "2026-03-30".into(),
                has_data: true,
                automatic_allowed: 2,
                automatic_denied: 2,
                ..Default::default()
            }
        );
    }

    #[tokio::test]
    async fn approval_stats_measure_grouped_answers_and_expiry_on_restart() {
        use crate::hub::approvals::{AskOptions, AskOutcome};
        use omabot_proto::Urgency;
        let dir = Hub::test_tempdir("approval-stats");
        let path = dir.path();
        let hub = Hub::for_tests_in(path.to_owned(), Store::open(path).unwrap());
        let bot = hub.test_front();
        let mut ids = Vec::new();
        for _ in 0..3 {
            let (q, outcome) = hub
                .ask_human(
                    &bot,
                    "¿Lo permites?".into(),
                    vec!["Sí".into(), "No".into()],
                    Urgency::Normal,
                    std::time::Duration::ZERO,
                    AskOptions {
                        approval: Some(Approval {
                            action: "tool:Read".into(),
                            scope: "prueba".into(),
                        }),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(outcome, AskOutcome::Pending);
            ids.push(q.id);
        }
        let (reply, _) = hub
            .answer_questions(vec![ids[0], ids[1], ids[0]], "No".into(), false)
            .unwrap();
        assert!(matches!(reply, Reply::Questions { questions } if questions.len() == 2));
        let now = now_ms();
        let day = hub.approval_day(now).to_string();
        let before = hub
            .approval_stats(now)
            .unwrap()
            .into_iter()
            .find(|d| d.date == day)
            .unwrap();
        assert_eq!(
            (
                before.human_received,
                before.human_denied,
                before.human_pending
            ),
            (3, 2, 1)
        );
        drop(hub);
        let hub = Hub::for_tests_in(path.to_owned(), Store::open(path).unwrap());
        let after = hub
            .approval_stats(now_ms())
            .unwrap()
            .into_iter()
            .find(|d| d.date == day)
            .unwrap();
        assert_eq!(
            (
                after.human_received,
                after.human_denied,
                after.human_pending,
                after.human_expired
            ),
            (3, 2, 0, 1)
        );
    }

    #[test]
    fn counts_only_yesterdays_automatic_decisions_by_source() {
        let hub = Hub::for_tests();
        let now = now_ms();
        let tz = hub.usage_tz();
        let (today, _) = crate::usage::window(UsageRange::Day, now, &tz);
        let (yesterday, _) = crate::usage::window(UsageRange::Day, today - 1, &tz);
        hub.db(|s| {
            for (at, tool, source, result) in [
                (yesterday - 1, AUTO_AUDIT, ToolSource::Omabot, "regla"),
                (yesterday, AUTO_AUDIT, ToolSource::Omabot, "regla"),
                (yesterday + 1, AUTO_AUDIT, ToolSource::Engine, "regla"),
                (
                    yesterday + 2,
                    "approval_prompt",
                    ToolSource::Omabot,
                    "regla",
                ),
                (today - 1, AUTO_AUDIT, ToolSource::Omabot, "juez"),
                (today, AUTO_AUDIT, ToolSource::Omabot, "regla"),
            ] {
                s.insert_timeline(
                    at,
                    None,
                    None,
                    None,
                    &TimelineItem::Tool {
                        tool: tool.into(),
                        source,
                        args: "Read(nota.txt)".into(),
                        result: Some(format!("{result} · motivo")),
                        is_error: false,
                        duration_ms: None,
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            hub.automatic_yesterday(now),
            Some(AutomaticApprovals {
                rules: 1,
                judge: 1,
                reads: 2,
                ..Default::default()
            })
        );
    }

    #[test]
    fn splits_yesterdays_automatic_decisions_by_kind_of_action() {
        let hub = Hub::for_tests();
        let now = now_ms();
        let (today, _) = crate::usage::window(UsageRange::Day, now, &hub.usage_tz());
        hub.db(|s| {
            for (pattern, result) in [
                ("Read(/srv/nota.txt)", "regla · motivo"),
                ("Grep(/srv)", "regla · motivo"),
                ("NotebookRead(/srv/notas.ipynb)", "juez · motivo"),
                ("Bash(cat /srv/Edit(1).txt)", "regla · motivo"),
                ("Edit(src/main.rs)", "regla · motivo"),
                // Aprobada, pero de una herramienta que no está en ningún tipo.
                ("HerramientaNueva(dato)", "regla · motivo"),
                // Un resultado que no es una aprobación no suma en ningún lado.
                ("Read(/srv/otra.txt)", "otro · motivo"),
            ] {
                s.insert_timeline(
                    today - 1,
                    None,
                    None,
                    None,
                    &TimelineItem::Tool {
                        tool: AUTO_AUDIT.into(),
                        source: ToolSource::Omabot,
                        args: pattern.into(),
                        result: Some(result.into()),
                        is_error: false,
                        duration_ms: None,
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            hub.automatic_yesterday(now),
            Some(AutomaticApprovals {
                alone: 0,
                rules: 5,
                judge: 1,
                reads: 3,
                commands: 1,
                edits: 1,
                other: 1,
            })
        );
    }
}
