//! Uso, cuotas y coste (#38).
//!
//! - Cada [`EngineEvent::Usage`](omabot_engines::EngineEvent::Usage) de un turno se apunta en
//!   `engine_usage` ([`Hub::record_usage`]) y sale en vivo como `usage_recorded`.
//! - `usage` suma por bot, motor o día en una ventana de calendario (ver `crate::usage`).
//! - Límites de la persona ([`UsageBudget`], en `daemon_settings`): al pasar del 80 % queda
//!   apuntado en la actividad del bot; al llegar al 100 % el turno se trata como un límite de
//!   uso (#39): sigue en un motor de respaldo (#40) si el límite es del motor, o espera al
//!   reinicio de la ventana si cabe en la espera máxima; si no, falla con el motivo.
//! - Los avisos de límite de uso de cada motor (#39) se recuerdan en memoria para enseñar en
//!   la vista «Uso» cuándo se reinicia.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use jiff::tz::TimeZone;
use omabot_engines::TurnUsage;
use omabot_proto::{
    BUDGET_WARN, Bot, BotId, BudgetStatus, ChannelId, EngineLimit, ErrorCode, Event,
    MAX_USAGE_BUDGETS, MessageId, UsageBudget, UsageGroup, UsageRange, UsageRecord, UsageReport,
    UsageTotals,
};

use super::{Failure, Hub, lock, now_ms};

/// Clave de los límites en `daemon_settings`.
const BUDGETS_KEY: &str = "usage_budgets";
/// Actividad del bot cuando un límite de la persona pasa del 80 %.
pub(crate) const BUDGET_TOOL: &str = "usage_budget";
/// Un aviso de límite de uso sin hora de reinicio se enseña durante este tiempo.
const UNKNOWN_RESET_SHOWN_MS: i64 = 5 * 3_600_000;

#[derive(Default)]
pub(crate) struct UsageState {
    /// Último aviso de límite de uso de cada motor (#39) desde que arrancó el daemon.
    limits: Mutex<HashMap<String, EngineLimit>>,
}

impl Hub {
    /// Zona de las ventanas de uso: la del parte diario (o la del sistema).
    pub(crate) fn usage_tz(&self) -> TimeZone {
        crate::routines::time_zone(self.brief_config().tz.as_deref())
            .unwrap_or_else(|_| TimeZone::system())
    }

    /// Límites de la persona (vacío si no hay o no se pueden leer).
    pub(crate) fn usage_budgets(&self) -> Vec<UsageBudget> {
        match self.db(|s| s.get_setting(BUDGETS_KEY)) {
            Ok(Some(json)) => serde_json::from_str(&json).unwrap_or_else(|e| {
                tracing::warn!("límites de uso ilegibles, se ignoran: {e}");
                Vec::new()
            }),
            Ok(None) => Vec::new(),
            Err(e) => {
                tracing::warn!("no se pudieron leer los límites de uso: {e}");
                Vec::new()
            }
        }
    }

    pub(crate) fn set_usage_budgets(
        &self,
        budgets: Vec<UsageBudget>,
    ) -> Result<Vec<UsageBudget>, Failure> {
        if budgets.len() > MAX_USAGE_BUDGETS {
            return Err((
                ErrorCode::BadRequest,
                format!("como mucho {MAX_USAGE_BUDGETS} límites de uso"),
            ));
        }
        let mut clean: Vec<UsageBudget> = Vec::new();
        for mut b in budgets {
            b.engine = b.engine.map(|e| e.trim().to_owned());
            b.validate().map_err(|e| (ErrorCode::BadRequest, e))?;
            if let Some(bot) = b.bot_id {
                self.dbx(|s| s.get_bot(bot))?
                    .ok_or_else(|| (ErrorCode::NotFound, format!("no existe el bot {bot}")))?;
            }
            // El último gana si hay dos para lo mismo.
            clean.retain(|c| !c.same_target(&b));
            clean.push(b);
        }
        let json = serde_json::to_string(&clean)
            .map_err(|e| (ErrorCode::Internal, format!("límites de uso: {e}")))?;
        self.dbx(|s| s.put_setting(BUDGETS_KEY, &json))?;
        tracing::info!(n = clean.len(), "límites de uso guardados");
        Ok(clean)
    }

    /// Apunta el uso que ha informado el motor `engine` en el turno `reply_id` (sin canal ni
    /// turno: una llamada aparte del daemon, como el ordenado de la memoria, #374).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_usage(
        &self,
        bot: &Bot,
        channel: Option<ChannelId>,
        reply_id: Option<MessageId>,
        engine: &str,
        model: Option<&str>,
        started: Instant,
        usage: TurnUsage,
    ) {
        let mut record = UsageRecord {
            ts_ms: now_ms(),
            bot_id: bot.id,
            channel_id: channel,
            turn_id: reply_id,
            task_id: reply_id.and_then(|_| self.turn_of(bot.id).1),
            engine: engine.to_owned(),
            unverified: omabot_engines::usage_scope_unverified(engine),
            model: usage
                .model
                .as_deref()
                .and_then(|m| self.safe_response_model(m))
                .or_else(|| model.and_then(|m| self.safe_response_model(m))),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            cost_micros: usage.cost_micros,
            duration_ms: Some(started.elapsed().as_millis() as u64),
            context_tokens: usage.context_tokens,
            context_window: usage.context_window,
        };
        // Lo de antes de este turno, para avisar solo al cruzar el 80 %.
        let watched: Vec<(UsageBudget, f64)> = self
            .usage_budgets()
            .into_iter()
            .filter(|b| b.engine.as_deref() == Some(engine) || b.bot_id == Some(bot.id))
            .filter_map(|b| {
                let used = self.budget_used(&b, record.ts_ms)?;
                let before = b.used_fraction(&used);
                Some((b, before))
            })
            .collect();
        if let Err(e) = self.db(|s| {
            let (Some(counter), Some(channel), Some(_)) = (usage.session_cost, channel, reply_id)
            else {
                return s.insert_usage(&record);
            };
            // Una sola referencia por bot, canal y motor. Una sesión nueva
            // sustituye la anterior, también tras compactar la conversación.
            let key = format!("usage-cost:{}:{channel}:{engine}", bot.id);
            if counter.resumed && record.cost_micros.is_none() {
                record.cost_micros = s
                    .get_setting(&key)?
                    .and_then(|value| serde_json::from_str::<(String, u64)>(&value).ok())
                    .filter(|(id, _)| *id == counter.session_id)
                    .map(|(_, previous)| {
                        counter
                            .total_micros
                            .checked_sub(previous)
                            .unwrap_or(counter.total_micros)
                    });
            }
            let value = serde_json::to_string(&(counter.session_id, counter.total_micros))?;
            s.insert_usage_with_setting(&record, &key, &value)
        }) {
            tracing::warn!(bot = %bot.id, "no se pudo apuntar el uso del turno: {e}");
            return;
        }
        tracing::debug!(bot = %bot.id, engine, input = record.input_tokens,
            output = record.output_tokens, "uso del turno apuntado");
        // Ha vuelto a contestar: si avisó de un límite, ya no está en él.
        lock(&self.usage.limits).remove(engine);
        for (b, before) in watched {
            let Some(used) = self.budget_used(&b, record.ts_ms) else {
                continue;
            };
            let after = b.used_fraction(&used);
            if before < BUDGET_WARN && after >= BUDGET_WARN {
                let detail = format!(
                    "Uso al {:.0} % del límite {} de {} ({}).",
                    (after * 100.0).min(999.0),
                    b.window.adjective(),
                    self.budget_label(&b),
                    b.describe()
                );
                tracing::info!(bot = %bot.id, "{detail}");
                let detail = self.record_engine_tool(bot.id, BUDGET_TOOL, &detail);
                let Some(reply_id) = reply_id else {
                    continue;
                };
                self.emit(Event::ToolActivity {
                    message_id: reply_id,
                    bot_id: bot.id,
                    tool: BUDGET_TOOL.into(),
                    detail,
                    task_id: record.task_id,
                });
            }
        }
        self.emit(Event::UsageRecorded {
            usage: Box::new(record),
        });
    }

    /// El motor `engine` ha avisado de su límite de uso (#39).
    pub(super) fn note_engine_limit(&self, engine: &str, resets_at_ms: Option<u64>) {
        lock(&self.usage.limits).insert(
            engine.to_owned(),
            EngineLimit {
                engine: engine.to_owned(),
                at_ms: now_ms(),
                resets_at_ms: resets_at_ms.and_then(|ms| i64::try_from(ms).ok()),
            },
        );
    }

    /// Lo gastado en la ventana actual de un límite.
    fn budget_used(&self, b: &UsageBudget, now: i64) -> Option<UsageTotals> {
        let (start, _) = crate::usage::window(b.window, now, &self.usage_tz());
        self.db(|s| s.usage_totals(start, b.engine.as_deref(), b.bot_id))
            .map_err(|e| tracing::warn!("no se pudo sumar el uso: {e}"))
            .ok()
    }

    fn budget_label(&self, b: &UsageBudget) -> String {
        match (&b.engine, b.bot_id) {
            (Some(e), _) => format!("el motor {e}"),
            (None, Some(id)) => match self.db(|s| s.get_bot(id)) {
                Ok(Some(bot)) => bot.name,
                _ => "un bot borrado".into(),
            },
            (None, None) => "?".into(),
        }
    }

    /// ¿Hay un límite agotado que impida empezar el turno? Con `engine`, los límites de ese
    /// motor; sin él, los del bot. Devuelve cuándo se reinicia (ms) y el motivo.
    pub(super) fn budget_block(&self, bot: &Bot, engine: Option<&str>) -> Option<(u64, String)> {
        let now = now_ms();
        let tz = self.usage_tz();
        self.usage_budgets()
            .into_iter()
            .filter(|b| match engine {
                Some(e) => b.engine.as_deref() == Some(e),
                None => b.engine.is_none() && b.bot_id == Some(bot.id),
            })
            .find_map(|b| {
                let used = self.budget_used(&b, now)?;
                (b.used_fraction(&used) >= 1.0).then(|| {
                    let (_, end) = crate::usage::window(b.window, now, &tz);
                    let caveat = if used.unverified_turns > 0 {
                        " El cálculo incluye uso no fiable."
                    } else {
                        ""
                    };
                    let reason = format!(
                        "Agotado el límite {} de uso de {} ({}; llevas {} tokens y {}). \
                         Se reinicia el {}. Puedes cambiarlo en «Uso» o con `omabot uso limite`.{caveat}",
                        b.window.adjective(),
                        self.budget_label(&b),
                        b.describe(),
                        omabot_proto::fmt_tokens(used.tokens()),
                        used.cost_text(),
                        crate::brief::long_date(&self.brief_config(), end)
                    );
                    (u64::try_from(end).unwrap_or(0), reason)
                })
            })
    }

    /// Informe de [`omabot_proto::Request::Usage`].
    pub(crate) fn usage_report(
        &self,
        range: UsageRange,
        group_by: UsageGroup,
    ) -> Result<UsageReport, Failure> {
        let now = now_ms();
        let tz = self.usage_tz();
        let (since, until) = crate::usage::window(range, now, &tz);
        let records = self.dbx(|s| s.list_usage(since, until))?;
        let names: HashMap<BotId, String> = self
            .dbx(|s| s.list_bots())?
            .into_iter()
            .map(|b| (b.id, b.name))
            .collect();
        let (total, rows) = crate::usage::group(&records, group_by, &names, &tz);
        let budgets = self
            .usage_budgets()
            .into_iter()
            .filter_map(|b| {
                let (start, end) = crate::usage::window(b.window, now, &tz);
                let used = self.budget_used(&b, now)?;
                Some(BudgetStatus {
                    label: match (&b.engine, b.bot_id) {
                        (Some(e), _) => e.clone(),
                        (None, Some(id)) => names
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| "(bot borrado)".into()),
                        (None, None) => "?".into(),
                    },
                    used_fraction: b.used_fraction(&used),
                    elapsed_fraction: omabot_proto::pace(start, end, now),
                    window_start_ms: start,
                    window_end_ms: end,
                    used,
                    budget: b,
                })
            })
            .collect();
        let mut limits: Vec<EngineLimit> = lock(&self.usage.limits)
            .values()
            .filter(|l| match l.resets_at_ms {
                Some(at) => at > now,
                None => now - l.at_ms < UNKNOWN_RESET_SHOWN_MS,
            })
            .cloned()
            .collect();
        limits.sort_by(|a, b| a.engine.cmp(&b.engine));
        let origins = match group_by {
            UsageGroup::Bot => self.dbx(|s| s.turns_by_origin(since, until))?,
            _ => Vec::new(),
        };
        Ok(UsageReport {
            range,
            group_by,
            since_ms: since,
            until_ms: until,
            total,
            rows,
            budgets,
            limits,
            origins,
        })
    }

    /// Uso del día anterior a `now` (en la zona del parte), para el parte diario: `None` si
    /// no hubo.
    pub(crate) fn usage_of_day_before(&self, now: i64) -> Option<UsageTotals> {
        let tz = self.usage_tz();
        let (today, _) = crate::usage::window(UsageRange::Day, now, &tz);
        let (yesterday, _) = crate::usage::window(UsageRange::Day, today - 1, &tz);
        let records = self.db(|s| s.list_usage(yesterday, today)).ok()?;
        let mut total = UsageTotals::default();
        for r in &records {
            total.add(r);
        }
        (total.turns > 0).then_some(total)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use omabot_proto::{Reply, Request};
    use omabot_store::Store;

    use super::*;
    use crate::hub::{After, TurnStatus};

    /// Hub de tests que no espera a ningún reinicio: un límite agotado hace fallar el turno.
    fn hub() -> Arc<Hub> {
        Hub::for_tests_owned_with(Store::open_in_memory().unwrap(), |c| {
            c.usage_limit.max_waits = 0;
        })
    }

    async fn say(hub: &Arc<Hub>, text: &str) -> TurnStatus {
        let ch = hub.test_front().channel_id.unwrap();
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: ch.to_string(),
                text: text.into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        match after {
            After::RunTurn(job) => hub.clone().run_turn(job).await,
            _ => panic!("esperaba un turno"),
        }
        hub.await_turn(reply_id, Duration::from_secs(10))
            .await
            .unwrap()
            .1
    }

    async fn report(hub: &Arc<Hub>, group_by: UsageGroup) -> UsageReport {
        let (Reply::Usage { report }, _) = hub
            .handle(Request::Usage {
                range: None,
                group_by: Some(group_by),
            })
            .await
        else {
            panic!("usage")
        };
        *report
    }

    #[tokio::test]
    async fn a_turn_with_simulated_usage_is_recorded_and_summed() {
        let hub = hub();
        let mut events = hub.events.subscribe();
        say(&hub, "/uso 1200 300 0.05").await;
        say(&hub, "/uso 800 100").await;
        // Un turno sin informe de uso no apunta nada.
        say(&hub, "hola").await;
        let r = report(&hub, UsageGroup::Engine).await;
        assert_eq!(r.total.turns, 2);
        assert_eq!(r.total.tokens(), 2400);
        assert_eq!(r.total.cost_micros, Some(50_000));
        assert_eq!(r.total.unpriced, 1);
        assert_eq!(r.rows.len(), 1);
        assert_eq!(r.rows[0].key, "fake");
        let front = hub.test_front();
        let r = report(&hub, UsageGroup::Bot).await;
        assert_eq!(r.rows[0].label, front.name);
        // El medidor de contexto lee el último.
        let (Reply::LastUsage { usage: Some(last) }, _) = hub
            .handle(Request::LastUsage {
                bot_id: front.id,
                channel_id: front.channel_id,
            })
            .await
        else {
            panic!("last_usage")
        };
        assert_eq!(
            (
                last.model.as_deref(),
                last.context_tokens,
                last.context_window
            ),
            (Some("fake-1"), Some(900), Some(200_000))
        );
        assert!(last.duration_ms.is_some() && last.turn_id.is_some());
        let mut seen = 0;
        while let Ok(p) = events.try_recv() {
            if let Event::UsageRecorded { .. } = p.event {
                seen += 1;
            }
        }
        assert_eq!(seen, 2);
        // Quién los pidió (#1649): solo los que informaron de uso.
        let origin = |origin, turns| omabot_proto::TurnsByOrigin {
            bot_id: front.id,
            origin,
            turns,
        };
        assert_eq!(r.origins, [origin(omabot_proto::TurnOrigin::Person, 2)]);
        let notice = hub
            .post_notice(&front, "Aviso\n[fake] /uso 10 5".into(), true)
            .unwrap()
            .unwrap();
        hub.await_turn(notice, Duration::from_secs(10))
            .await
            .unwrap();
        let r = report(&hub, UsageGroup::Bot).await;
        assert_eq!(
            r.origins,
            [
                origin(omabot_proto::TurnOrigin::Person, 2),
                origin(omabot_proto::TurnOrigin::System, 1),
            ]
        );
        assert!(report(&hub, UsageGroup::Engine).await.origins.is_empty());
    }

    // Datos simulados, sin CLI, credenciales ni contenido de conversaciones.
    fn report_claude(hub: &Hub, session: &str, resumed: bool, total: u32) {
        use omabot_engines::{ClaudeStreamParser, EngineEvent};
        let front = hub.test_front();
        let mut parser = ClaudeStreamParser::for_session(resumed.then(|| session.to_owned()));
        parser.handle_line(
            &serde_json::json!({"type":"system","subtype":"init",
            "session_id":session,"claude_code_version":"2.1.277"})
            .to_string(),
        );
        let result = serde_json::json!({"type":"result","subtype":"success","session_id":session,
            "total_cost_usd":f64::from(total) / 1e6, "usage":{"input_tokens":10,"output_tokens":3,
            "cache_read_input_tokens":5,"cache_creation_input_tokens":1}});
        let events = parser.handle_line(&result.to_string());
        let EngineEvent::Usage(usage) = &events[0] else {
            panic!("uso")
        };
        hub.record_usage(
            &front,
            front.channel_id,
            Some(uuid::Uuid::now_v7()),
            "claude",
            None,
            Instant::now(),
            usage.clone(),
        );
    }

    #[tokio::test]
    async fn resumed_usage_and_budgets_survive_daemon_restart() {
        let dir = Hub::test_tempdir("omabot-usage-");
        let open = || Hub::for_tests_owned_with(Store::open(dir.path()).unwrap(), |_| {});
        let hub = open();
        hub.set_usage_budgets(vec![UsageBudget {
            engine: Some("claude".into()),
            bot_id: None,
            window: UsageRange::Day,
            max_tokens: None,
            max_cost_micros: Some(1000),
        }])
        .unwrap();
        report_claude(&hub, "a", false, 300);
        hub.close_database().await;
        drop(hub);
        let hub = open();
        report_claude(&hub, "a", true, 500);
        report_claude(&hub, "a", true, 900);
        let total = hub.db(|s| s.usage_totals(0, Some("claude"), None)).unwrap();
        assert_eq!(total.cost_micros, Some(900));
        assert_eq!(
            (
                total.input_tokens,
                total.output_tokens,
                total.cache_read_tokens,
                total.cache_write_tokens
            ),
            (30, 9, 15, 3)
        );
        assert!(
            hub.budget_block(&hub.test_front(), Some("claude"))
                .is_none()
        );
        report_claude(&hub, "a", true, 1000);
        assert!(
            hub.budget_block(&hub.test_front(), Some("claude"))
                .is_some()
        );
    }

    #[tokio::test]
    async fn resumed_usage_without_baseline_is_unpriced_then_resets_safely() {
        let hub = hub();
        report_claude(&hub, "anterior", true, 8000);
        report_claude(&hub, "anterior", true, 8050);
        report_claude(&hub, "anterior", true, 20);
        report_claude(&hub, "anterior", true, 35);
        report_claude(&hub, "compactada", false, 80);
        report_claude(&hub, "compactada", true, 95);
        let rows = hub.db(|s| s.list_usage(0, i64::MAX)).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.cost_micros).collect::<Vec<_>>(),
            [None, Some(50), Some(20), Some(15), Some(80), Some(15)]
        );
        assert!(rows.iter().all(|r| r.unverified));
    }

    #[tokio::test]
    async fn budgets_warn_at_80_percent_and_block_at_the_limit() {
        let hub = hub();
        let (bad, _) = hub
            .handle(Request::SetUsageBudgets {
                budgets: vec![UsageBudget {
                    engine: None,
                    bot_id: None,
                    window: UsageRange::Day,
                    max_tokens: Some(10),
                    max_cost_micros: None,
                }],
            })
            .await;
        assert!(matches!(bad, Reply::Error { .. }), "{bad:?}");
        let (Reply::UsageBudgets { budgets }, _) = hub
            .handle(Request::SetUsageBudgets {
                budgets: vec![UsageBudget {
                    engine: Some("fake".into()),
                    bot_id: None,
                    window: UsageRange::Day,
                    max_tokens: Some(1000),
                    max_cost_micros: None,
                }],
            })
            .await
        else {
            panic!("set")
        };
        assert_eq!(budgets.len(), 1);
        say(&hub, "/uso 500 0").await;
        let front = hub.test_front();
        let warned = |hub: &Hub| {
            hub.db(|s| s.timeline_tool_since(BUDGET_TOOL, 0))
                .unwrap()
                .len()
        };
        assert_eq!(warned(&hub), 0);
        say(&hub, "/uso 350 0").await;
        assert_eq!(warned(&hub), 1, "aviso al cruzar el 80 %");
        let r = report(&hub, UsageGroup::Engine).await;
        let b = &r.budgets[0];
        assert!((b.used_fraction - 0.85).abs() < 1e-9);
        assert!(b.elapsed_fraction > 0.0 && b.elapsed_fraction <= 1.0);
        assert!(b.window_end_ms > now_ms());
        say(&hub, "/uso 200 0").await;
        assert_eq!(warned(&hub), 1, "un solo aviso");
        // Agotado: el siguiente turno no llega al motor y falla con el motivo.
        assert!(hub.budget_block(&front, Some("fake")).is_some());
        assert!(hub.budget_block(&front, None).is_none());
        let before = report(&hub, UsageGroup::Engine).await.total.turns;
        let status = say(&hub, "/uso 1 1").await;
        let TurnStatus::Failed { error } = status else {
            panic!("{status:?}")
        };
        assert!(error.contains("Agotado el límite diario"), "{error}");
        assert_eq!(report(&hub, UsageGroup::Engine).await.total.turns, before);
        // Un límite del bot (no del motor) también para.
        hub.set_usage_budgets(vec![UsageBudget {
            engine: None,
            bot_id: Some(front.id),
            window: UsageRange::Month,
            max_tokens: Some(100),
            max_cost_micros: None,
        }])
        .unwrap();
        assert!(hub.budget_block(&front, Some("fake")).is_none());
        assert!(hub.budget_block(&front, None).is_some());
        let status = say(&hub, "hola").await;
        assert!(
            matches!(&status, TurnStatus::Failed { error } if error.contains("límite mensual")),
            "{status:?}"
        );
    }

    #[tokio::test]
    async fn the_brief_counts_yesterday_only() {
        let hub = hub();
        let front = hub.test_front();
        let now = now_ms();
        let (today, _) = crate::usage::window(UsageRange::Day, now, &hub.usage_tz());
        let rec = |ts: i64, input: u64| UsageRecord {
            ts_ms: ts,
            bot_id: front.id,
            channel_id: None,
            turn_id: None,
            task_id: None,
            engine: "claude".into(),
            unverified: false,
            model: None,
            input_tokens: input,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_micros: None,
            duration_ms: None,
            context_tokens: None,
            context_window: None,
        };
        assert_eq!(hub.usage_of_day_before(now), None);
        hub.db(|s| s.insert_usage(&rec(today - 1000, 700))).unwrap();
        hub.db(|s| s.insert_usage(&rec(today + 1, 5))).unwrap();
        hub.db(|s| s.insert_usage(&rec(today - 3 * 86_400_000, 9)))
            .unwrap();
        let y = hub.usage_of_day_before(now).unwrap();
        assert_eq!((y.turns, y.input_tokens), (1, 700));
        let content = hub.brief_content("hoy", now - 3_600_000, now);
        assert_eq!(content.usage_yesterday, Some(y));
    }
}
