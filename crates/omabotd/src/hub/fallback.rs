//! Motores de respaldo por bot (#40).
//!
//! Cada bot puede tener una lista ordenada de motores (`codex`, `ollama:qwen3`…, ver
//! [`FallbackConfig`]). Si su motor agota el límite de uso de la suscripción o falla por la
//! cuenta (cuota sin reinicio, credenciales, facturación; ver
//! [`omabot_engines::limits::provider_failure`]), el turno se repite **una vez** en el siguiente
//! motor de la lista que sirva, en una sesión nueva y con un traspaso breve: el mensaje original
//! y una nota de por qué cambia. En el canal queda un aviso y en la línea de tiempo y el log, el
//! cambio.
//!
//! Con `quota_only` (#749) se autoriza exclusivamente un relevo por cuota. Tampoco
//! se transfieren las variables secretas del bot ni su sesión del proveedor.
//!
//! No se cambia de motor:
//! - ante un rechazo de la petición (HTTP 400, #338) ni ante un fallo cualquiera: otro motor no
//!   lo arreglaría;
//! - si el turno ya había usado herramientas: repetirlo en otra sesión repetiría sus efectos;
//! - con «esperar al reinicio» (`wait_for_reset`), ante un límite de uso: se espera como sin
//!   respaldo (#330);
//! - a un motor que no garantiza la solo lectura en una ronda (#219), ni a uno que no aplica las
//!   reglas de permisos del bot si el bot tiene reglas (#69).
//!
//! Sin lista, o si ninguno sirve, todo sigue como antes: espera al reinicio del límite o falla.

use std::sync::Arc;

use omabot_engines::Engine;
use omabot_engines::limits::ProviderFailure;
use omabot_proto::{
    Author, Bot, BotId, Channel, Event, FallbackConfig, MAX_FALLBACK_ENGINES, Message, MessageId,
    Reply, now_ms,
};

use super::{Failure, Hub, TurnEnd, bad, not_found};
use crate::config::{ENGINE_DEFAULT, KNOWN_ENGINES};

/// Actividad del bot cuando su turno pasa a un motor de respaldo.
pub(super) const FALLBACK_TOOL: &str = "engine_fallback";

/// Por qué se deja un motor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SwitchReason {
    /// Límite de uso de la suscripción (#39).
    UsageLimit,
    /// Fallo de la cuenta del proveedor.
    Provider(ProviderFailure),
}

impl SwitchReason {
    pub(super) fn quota(self) -> bool {
        matches!(
            self,
            Self::UsageLimit | Self::Provider(ProviderFailure::Quota)
        )
    }

    fn text(self) -> &'static str {
        match self {
            Self::UsageLimit => "llegó al límite de uso",
            Self::Provider(p) => p.reason(),
        }
    }
}

/// Conserva la causa del bloqueo (#364), también si falla el intento auxiliar.
pub(super) fn blocked(detail: &str) -> TurnEnd {
    TurnEnd::UsageLimit {
        resets_at_ms: None,
        error: format!("Se agotó la cuota del motor principal. {detail}"),
        effects: true,
    }
}

pub(super) fn auxiliary_end(end: TurnEnd, label: &str) -> TurnEnd {
    let detail = match end {
        TurnEnd::Empty { .. } => "sin respuesta".to_owned(),
        TurnEnd::Failed(msg) | TurnEnd::LostSession(msg) => msg,
        // Conserva en particular el diagnóstico de sesión perdida y la cancelación.
        other => return other,
    };
    blocked(&format!(
        "Falló el auxiliar {label}: {detail}. Revisa la actividad antes de retomar el turno."
    ))
}

pub(super) fn same_account(primary: &str, auxiliary: &str) -> bool {
    use omabot_engines::{ENGINE_CODEX, ENGINE_CODEX_APP, ENGINE_FAKE};
    primary != ENGINE_FAKE
        && (primary == auxiliary
            || matches!(primary, ENGINE_CODEX | ENGINE_CODEX_APP)
                && matches!(auxiliary, ENGINE_CODEX | ENGINE_CODEX_APP))
}

/// Motor de respaldo en el que sigue el turno.
pub(super) struct ActiveEngine {
    pub engine: Arc<dyn Engine>,
    /// `codex` o `ollama (qwen3)`, para los avisos.
    pub label: String,
}

/// Lo que el turno exige al motor de respaldo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Needs {
    /// Ronda (#219): turno de solo lectura.
    pub read_only: bool,
    /// El bot tiene reglas de permisos (#69).
    pub rules: bool,
}

/// Por qué no sirve `engine` para el turno, o `None` si sirve.
pub(super) fn unfit(engine: &dyn Engine, needs: Needs) -> Option<&'static str> {
    if needs.read_only && !engine.read_only() {
        Some("no garantiza un turno de solo lectura")
    } else if needs.rules && !engine.enforces_permission_rules() {
        Some("no aplica las reglas de permisos del bot")
    } else {
        None
    }
}

/// Etiqueta pública: el modelo configurado es texto libre y podría contener datos privados.
pub(super) fn label(engine: &str, _model: Option<&str>) -> String {
    if KNOWN_ENGINES.contains(&engine) {
        engine.to_owned()
    } else {
        "motor desconocido".into()
    }
}

/// Clave de una entrada para no repetir motor: `codex` o `ollama:qwen3`.
pub(super) fn key(engine: &str, model: Option<&str>) -> String {
    match model {
        Some(m) => format!("{engine}:{m}"),
        None => engine.to_owned(),
    }
}

/// Prompt del turno en el motor de respaldo: una nota y el mensaje original.
pub(super) fn handoff(prompt: &str, from: &str, to: &str, reason: SwitchReason) -> String {
    format!(
        "(Aviso de omaBOT: este turno sigue en {to} porque {from} {}. Es una sesión nueva: no \
         tienes lo hablado antes con otro motor. Responde al mensaje, que va a continuación.)\n\n\
         {prompt}",
        reason.text()
    )
}

/// Aviso en el canal.
pub(super) fn notice(from: &str, to: &str, reason: SwitchReason) -> String {
    format!(
        "Continuado en {to} porque {from} {}. En el próximo turno normal se intentará de nuevo el principal.",
        reason.text()
    )
}

/// Normaliza y valida una configuración de respaldo.
pub(super) fn normalize(cfg: FallbackConfig) -> Result<FallbackConfig, Failure> {
    let mut engines: Vec<String> = Vec::new();
    for entry in cfg.engines {
        let (engine, model) = FallbackConfig::split_entry(&entry);
        if engine.is_empty() {
            continue;
        }
        if engine == ENGINE_DEFAULT || !KNOWN_ENGINES.contains(&engine) {
            return Err(bad("motor de respaldo desconocido"));
        }
        if model.is_some_and(|m| m.contains(['\n', '\r']) || m.chars().count() > 200) {
            return Err(bad("modelo de respaldo inválido"));
        }
        let k = key(engine, model);
        if !engines.contains(&k) {
            engines.push(k);
        }
    }
    if engines.len() > MAX_FALLBACK_ENGINES {
        return Err(bad(format!(
            "como mucho {MAX_FALLBACK_ENGINES} motores de respaldo"
        )));
    }
    if cfg.quota_only && (engines.len() > 1 || cfg.wait_for_reset) {
        return Err(bad(
            "El relevo por cuota admite un solo auxiliar y no espera al reinicio.",
        ));
    }
    Ok(FallbackConfig { engines, ..cfg })
}

impl Hub {
    pub(super) fn get_fallback(&self, bot_id: BotId) -> Result<Reply, Failure> {
        let bot = self.active_bot(bot_id)?;
        let fallback = self.dbx(|s| s.bot_fallback(bot.id))?;
        Ok(Reply::Fallback {
            bot_id: bot.id,
            fallback,
        })
    }

    pub(super) fn set_fallback(
        &self,
        bot_id: BotId,
        fallback: FallbackConfig,
    ) -> Result<Reply, Failure> {
        let _guard = super::lock(&self.config_lock);
        let bot = self.active_bot(bot_id)?;
        let fallback = normalize(fallback)?;
        if fallback.quota_only
            && let Some(entry) = fallback.engines.first()
        {
            let (id, _) = FallbackConfig::split_entry(entry);
            if same_account(self.resolve_engine(&bot.engine), id) {
                return Err(bad("Elige otro motor para el relevo por cuota."));
            }
        }
        if !self.dbx(|s| s.set_bot_fallback(bot.id, &fallback))? {
            return Err(not_found(format!("no existe el bot {bot_id}")));
        }
        tracing::info!(bot = %bot.id, count = fallback.engines.len(),
            wait_for_reset = fallback.wait_for_reset, "motores de respaldo cambiados");
        Ok(Reply::Fallback {
            bot_id: bot.id,
            fallback,
        })
    }

    /// Respaldo del bot; si no se puede leer, ninguno.
    pub(super) fn fallback_of(&self, bot_id: BotId) -> FallbackConfig {
        self.dbx(|s| s.bot_fallback(bot_id))
            .unwrap_or_else(|(_, e)| {
                tracing::warn!(bot = %bot_id, "no se pudo leer el respaldo del bot: {e}");
                FallbackConfig::default()
            })
    }

    /// ¿Está el motor `id` instalado y listo? Lo que la detección conoce, según ella; el resto
    /// (motores de API), si se puede construir.
    pub(super) async fn engine_ready(&self, id: &str) -> bool {
        if id == omabot_engines::ENGINE_FAKE {
            return true;
        }
        let (_, detected) = self.catalog.detected(false).await;
        match detected.iter().find(|e| e.id == id) {
            Some(info) => info.available,
            None => true,
        }
    }

    /// El siguiente motor de la lista que sirve para este turno. Los que mira (sirvan o no) van
    /// a `tried`, para no volver a ellos en el mismo turno.
    pub(super) async fn next_fallback(
        &self,
        bot: &Bot,
        round: bool,
        list: &FallbackConfig,
        tried: &mut Vec<String>,
    ) -> Option<ActiveEngine> {
        let needs = Needs {
            read_only: round,
            rules: !self.permission_rules(bot.id).ok()?.is_empty(),
        };
        for (index, entry) in list.engines.iter().enumerate() {
            let (id, model) = FallbackConfig::split_entry(entry);
            let k = key(id, model);
            // Cambiar solo el modelo del mismo proveedor reutilizaría su cuenta.
            if list.quota_only && same_account(self.resolve_engine(&bot.engine), id) {
                continue;
            }
            if tried.contains(&k) {
                continue;
            }
            tried.push(k);
            let name = format!("{} (respaldo {})", label(id, model), index + 1);
            // El sondeo de las API alojadas desconoce la configuración del llavero.
            // Para el relevo usamos la misma ficha que el selector de la app.
            let ready = if list.quota_only && crate::engines::api_engine(id).is_some() {
                matches!(self.engine_entry(id).await, Ok(Reply::Engine { engine })
                    if engine.available || (engine.status == omabot_proto::EngineStatus::Unchecked
                        && (engine.base_url.is_some() || engine.default_base_url.is_some())
                        && (!engine.needs_api_key || engine.has_api_key)))
            } else {
                self.engine_ready(id).await
            };
            if !ready {
                tracing::info!(bot = %bot.id, engine = %name, "respaldo: motor no disponible");
                continue;
            }
            let engine = match self.build_engine_for_bot(bot, id, model).await {
                Ok(e) => e,
                Err(_) => {
                    tracing::info!(bot = %bot.id, engine = %name, "respaldo: no se puede usar");
                    continue;
                }
            };
            // No dar al auxiliar herramientas nativas sin control de permisos.
            if list.quota_only && !engine.tool_free() && !engine.enforces_permission_rules() {
                continue;
            }
            if let Some(why) = unfit(engine.as_ref(), needs) {
                tracing::info!(bot = %bot.id, engine = %name, "respaldo: se salta porque {why}");
                continue;
            }
            return Some(ActiveEngine {
                engine,
                label: name,
            });
        }
        None
    }

    /// Prepara el aviso sin publicarlo: una ronda o un intento pueden terminar en silencio.
    pub(super) fn fallback_notice(
        &self,
        bot: &Bot,
        channel: &Channel,
        reply_id: MessageId,
        from: &str,
        to: &str,
        reason: SwitchReason,
    ) -> Message {
        let text = notice(from, to, reason);
        Message {
            id: omabot_store::new_id(),
            channel_id: channel.id,
            author: Author::System,
            text: format!("{}: {text}", bot.name),
            client_id: None,
            engine: None,
            model: None,
            notice_for: Some(reply_id),
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        }
    }

    /// Deja `text` como mensaje de sistema en `channel`, sin turno de nadie.
    pub(super) fn post_channel_note(&self, channel: &Channel, text: &str) {
        let msg = Message {
            id: omabot_store::new_id(),
            channel_id: channel.id,
            author: Author::System,
            text: text.to_owned(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        if let Err(e) = self.db(|s| s.insert_message(&msg)) {
            tracing::warn!(channel = %channel.id, "no se pudo dejar el aviso en el canal: {e}");
            return;
        }
        self.emit(Event::MessageCreated { message: msg });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_engines::{BoxFuture, EngineError, EngineStream, Turn};

    struct Probe {
        read_only: bool,
        rules: bool,
    }

    impl Engine for Probe {
        fn name(&self) -> &'static str {
            "probe"
        }
        fn read_only(&self) -> bool {
            self.read_only
        }
        fn enforces_permission_rules(&self) -> bool {
            self.rules
        }
        fn start(&self, _turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
            Box::pin(async { Err(EngineError::Unavailable("probe".into())) })
        }
    }

    #[test]
    fn rounds_need_read_only_and_bots_with_rules_need_an_engine_that_applies_them() {
        let plain = Probe {
            read_only: false,
            rules: false,
        };
        let strict = Probe {
            read_only: true,
            rules: true,
        };
        let free = Needs {
            read_only: false,
            rules: false,
        };
        assert_eq!(unfit(&plain, free), None);
        let round = Needs {
            read_only: true,
            ..free
        };
        assert!(unfit(&plain, round).unwrap().contains("solo lectura"));
        assert_eq!(unfit(&strict, round), None);
        let rules = Needs {
            rules: true,
            ..free
        };
        assert!(unfit(&plain, rules).unwrap().contains("reglas de permisos"));
        assert_eq!(unfit(&strict, rules), None);
    }

    #[test]
    fn labels_do_not_expose_untrusted_identifiers() {
        assert_eq!(label("fake", Some("https://ejemplo.invalid/clave")), "fake");
        assert_eq!(label("fake", Some("/ruta/privada")), "fake");
        assert_eq!(
            label("https://ejemplo.invalid/clave", None),
            "motor desconocido"
        );
        let error = normalize(FallbackConfig {
            engines: vec!["https://ejemplo.invalid/clave".into()],
            ..FallbackConfig::default()
        })
        .unwrap_err();
        assert!(!error.1.contains("ejemplo"));
    }

    #[test]
    fn config_is_normalized_and_unknown_engines_are_refused() {
        let cfg = normalize(FallbackConfig {
            engines: vec![
                " codex ".into(),
                "ollama:qwen3:8b".into(),
                "codex".into(),
                "".into(),
                "ollama: ".into(),
            ],
            wait_for_reset: true,
            quota_only: false,
        })
        .unwrap();
        assert_eq!(cfg.engines, ["codex", "ollama:qwen3:8b", "ollama"]);
        assert!(cfg.wait_for_reset);
        assert_eq!(
            FallbackConfig::split_entry("ollama:qwen3:8b"),
            ("ollama", Some("qwen3:8b"))
        );
        for bad in ["nadie", "default", "default:x"] {
            assert!(
                normalize(FallbackConfig {
                    engines: vec![bad.into()],
                    wait_for_reset: false,
                    quota_only: false,
                })
                .is_err(),
                "{bad}"
            );
        }
        let many = FallbackConfig {
            engines: (0..=MAX_FALLBACK_ENGINES)
                .map(|i| format!("ollama:m{i}"))
                .collect(),
            wait_for_reset: false,
            quota_only: false,
        };
        assert!(normalize(many).is_err());
    }

    fn quota_config() -> FallbackConfig {
        FallbackConfig {
            engines: vec!["fake:auxiliar".into()],
            quota_only: true,
            wait_for_reset: false,
        }
    }

    #[test]
    fn quota_policy_is_opt_in_and_rejects_chains_or_waits() {
        let legacy: FallbackConfig = serde_json::from_str(r#"{"engines":["claude"]}"#).unwrap();
        assert!(!legacy.quota_only);
        assert!(
            normalize(FallbackConfig {
                wait_for_reset: true,
                ..quota_config()
            })
            .is_err()
        );
        assert!(
            normalize(FallbackConfig {
                engines: vec!["claude".into(), "codex-app".into()],
                ..quota_config()
            })
            .is_err()
        );
        assert!(same_account("codex", "codex-app"));
        assert!(same_account("claude", "claude"));
        assert!(!same_account("claude", "codex-app"));
    }

    #[tokio::test]
    async fn repeated_provider_labels_use_order_without_model_values() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let config = FallbackConfig {
            engines: vec!["fake:modelo-uno".into(), "fake:modelo-dos".into()],
            ..FallbackConfig::default()
        };
        let mut tried = vec![key("fake", None)];
        let first = hub
            .next_fallback(&bot, false, &config, &mut tried)
            .await
            .unwrap();
        let second = hub
            .next_fallback(&bot, false, &config, &mut tried)
            .await
            .unwrap();
        assert_eq!(first.label, "fake (respaldo 1)");
        assert_eq!(second.label, "fake (respaldo 2)");
        let first_notice = notice("fake (principal)", &first.label, SwitchReason::UsageLimit);
        let second_notice = notice(&first.label, &second.label, SwitchReason::UsageLimit);
        assert!(first_notice.contains("fake (principal)"));
        assert!(second_notice.contains("fake (respaldo 1)"));
        assert!(second_notice.contains("fake (respaldo 2)"));
        assert!(!first_notice.contains("modelo-uno"));
        assert!(!second_notice.contains("modelo-dos"));
    }

    #[test]
    fn handoff_drops_adapter_authority_but_keeps_origin_and_taint() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let origin = omabot_proto::TurnOrigin::Bot;
        let turn = hub.fake_turn(&bot, origin);
        hub.set_native_permission_inputs(turn);
        hub.taint_turn(bot.id, "datos externos");
        assert!(hub.turn_info(bot.id).native_permission_inputs);
        hub.reset_engine_authority(turn);
        let info = hub.turn_info(bot.id);
        assert!(!info.native_permission_inputs);
        assert_eq!(info.origin, Some(origin));
        assert!(info.tainted.is_some());
    }

    async fn attempt(hub: &Arc<Hub>, bot: &Bot, prompt: &str) -> crate::hub::TurnStatus {
        let (reply, after) = hub
            .handle(omabot_proto::Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: prompt.into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let (Reply::MessageAccepted { reply_id: turn, .. }, crate::hub::After::RunTurn(job)) =
            (reply, after)
        else {
            panic!("mensaje rechazado");
        };
        hub.clone().run_turn(job).await;
        hub.await_turn(turn, std::time::Duration::from_secs(8))
            .await
            .unwrap()
            .1
    }

    fn switches(hub: &Hub, bot: &Bot) -> usize {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 100))
            .unwrap()
            .iter()
            .filter(|m| m.author == Author::System && m.text.contains("Continuado en fake"))
            .count()
    }

    #[tokio::test]
    async fn coordinator_gets_one_reply_and_keeps_primary_and_context() {
        use crate::hub::TurnStatus;
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        hub.set_fallback(bot.id, quota_config()).unwrap();
        let TurnStatus::Done { .. } = attempt(&hub, &bot, "Mensaje previo").await else {
            panic!("falta sesión principal");
        };
        let session = || {
            hub.db(|s| s.engine_session(bot.id, bot.channel_id.unwrap(), "fake"))
                .unwrap()
                .unwrap()
        };
        let prior = session();
        let value = "dato-privado-del-doble";
        let secret = omabot_proto::BotSecret {
            name: "DATO_PRINCIPAL".into(),
            purpose: "prueba".into(),
            scope: String::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        hub.secrets.set("ref-ficticia", "prueba", value).unwrap();
        hub.db(|s| s.upsert_bot_secret(bot.id, &secret, "ref-ficticia"))
            .unwrap();
        hub.timeline.remember_secret(value);
        assert_eq!(hub.safe_response_model(value), None);
        assert_eq!(hub.safe_response_model("modelo-1"), Some("modelo-1".into()));
        assert_eq!(
            hub.safe_response_model("https://ejemplo.invalid/modelo"),
            None
        );
        assert_eq!(hub.safe_response_model("/ruta/modelo"), None);
        assert!(hub.secrets_section(&bot).contains("DATO_PRINCIPAL"));
        hub.test_message(
            bot.channel_id.unwrap(),
            &format!("Proyecto Alondra. {value}"),
        );
        let mut events = hub.subscribe();
        // Consumir durante el turno evita perder el final si el texto produce muchos deltas.
        let terminal = tokio::spawn(async move {
            tokio::time::timeout(std::time::Duration::from_secs(30), async move {
                loop {
                    match events.recv().await {
                        Ok(Event::MessageDone {
                            message_id, engine, ..
                        }) => {
                            break Some((message_id, engine));
                        }
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            continue;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break None,
                    }
                }
            })
            .await
        });
        let TurnStatus::Done { text } = attempt(&hub, &bot, "/limite 0 /system").await else {
            panic!("falta el relevo");
        };
        assert!(text.contains("Alondra"), "{text}");
        assert!(!text.contains(value) && !text.contains("DATO_PRINCIPAL"));
        let messages = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 100))
            .unwrap();
        assert_eq!(
            messages
                .iter()
                .filter(|m| matches!(m.author, Author::Bot { .. }))
                .count(),
            2
        );
        assert_eq!(switches(&hub, &bot), 1);
        let response = messages
            .iter()
            .rev()
            .find(|m| matches!(m.author, Author::Bot { .. }))
            .unwrap();
        let (message_id, engine) = terminal
            .await
            .unwrap()
            .expect("no llegó el evento final a tiempo")
            .expect("se cerró el bus de eventos");
        assert_eq!(message_id, response.id);
        assert_eq!(engine.as_deref(), Some("fake"));
        assert_eq!(response.engine.as_deref(), Some("fake"));
        assert!(
            messages
                .iter()
                .any(|m| m.author == Author::System && m.notice_for == Some(response.id))
        );
        assert!(matches!(
            attempt(&hub, &bot, "Turno principal").await,
            TurnStatus::Done { .. }
        ));
        let messages = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 100))
            .unwrap();
        let response = messages
            .iter()
            .rev()
            .find(|m| matches!(m.author, Author::Bot { .. }))
            .unwrap();
        assert!(
            messages
                .iter()
                .any(|m| m.notice_for == Some(response.id) && m.text.contains("ha vuelto"))
        );
        assert_eq!(
            session(),
            prior,
            "el auxiliar no sobrescribe la sesión del principal"
        );
        assert_eq!(hub.test_front().engine, bot.engine);
        assert_eq!(hub.fallback_of(bot.id), quota_config());
    }

    #[tokio::test]
    async fn quota_only_requires_explicit_exhaustion_even_with_budget_available() {
        use crate::hub::TurnStatus;
        use omabot_proto::{UsageBudget, UsageRange};

        let hub = Hub::for_tests_with(|cfg| cfg.usage_limit.max_waits = 0);
        let bot = hub.test_front();
        hub.set_fallback(bot.id, quota_config()).unwrap();
        hub.set_usage_budgets(vec![UsageBudget {
            engine: None,
            bot_id: Some(bot.id),
            window: UsageRange::Month,
            max_tokens: Some(100),
            max_cost_micros: None,
        }])
        .unwrap();
        for message in [
            "HTTP 429 RESOURCE_EXHAUSTED: too many requests per minute, retry in 2 seconds",
            "status code 403: quota exceeded",
            "status code 401: quota exceeded",
            "status code 401: insufficient_quota",
            "status code: 403: exceeded your current quota",
            "RESOURCE_EXHAUSTED",
            "quota exceeded",
        ] {
            assert!(hub.budget_block(&bot, None).is_none());
            let status = attempt(&hub, &bot, &format!("/error-proveedor {message}")).await;
            assert!(
                matches!(status, TurnStatus::Failed { .. }),
                "{message}: {status:?}"
            );
            assert_eq!(switches(&hub, &bot), 0, "{message}");
        }
        let status = attempt(&hub, &bot, "/error-proveedor HTTP 429: insufficient_quota").await;
        assert!(matches!(status, TurnStatus::Done { .. }), "{status:?}");
        assert_eq!(switches(&hub, &bot), 1);
    }

    #[tokio::test]
    async fn primary_usage_can_exhaust_the_bot_budget_before_handoff() {
        use crate::hub::TurnStatus;
        use omabot_proto::{UsageBudget, UsageRange};

        let hub = Hub::for_tests_with(|cfg| cfg.usage_limit.max_waits = 0);
        let bot = hub.test_front();
        hub.set_fallback(bot.id, quota_config()).unwrap();
        hub.set_usage_budgets(vec![UsageBudget {
            engine: None,
            bot_id: Some(bot.id),
            window: UsageRange::Month,
            max_tokens: Some(10),
            max_cost_micros: None,
        }])
        .unwrap();
        // La primera cuota deja margen. La segunda alcanza el tope compartido
        // justo antes del relevo, sin herramientas ni texto que impidan repetir.
        assert!(matches!(
            attempt(&hub, &bot, "/cuota-con-uso").await,
            TurnStatus::Done { .. }
        ));
        assert_eq!(switches(&hub, &bot), 1);
        assert!(hub.budget_block(&bot, None).is_none());
        let status = attempt(&hub, &bot, "/cuota-con-uso").await;
        assert!(
            matches!(&status, TurnStatus::Failed { error } if error.contains("límite mensual")),
            "{status:?}"
        );
        assert!(hub.budget_block(&bot, None).is_some());
        assert_eq!(switches(&hub, &bot), 1);
    }

    #[tokio::test]
    async fn rejects_non_quota_and_effects_and_never_switches_a_second_time() {
        use crate::hub::TurnStatus;
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        assert!(matches!(
            attempt(&hub, &bot, "/cuota").await,
            TurnStatus::Failed { .. }
        ));
        hub.set_fallback(bot.id, quota_config()).unwrap();
        for prompt in ["/auth", "/rechazo", "/fail", "/cuota-con-efectos"] {
            let TurnStatus::Failed { error } = attempt(&hub, &bot, prompt).await else {
                panic!("{prompt}");
            };
            if prompt.ends_with("efectos") {
                assert!(error.contains("retoma solo lo pendiente"), "{error}");
            }
            assert_eq!(switches(&hub, &bot), 0);
        }
        // El guion se aplica tanto al turno inicial como al mensaje de traspaso.
        assert!(matches!(
            attempt(&hub, &bot, "[fake] /cuota").await,
            TurnStatus::Failed { .. }
        ));
        assert_eq!(switches(&hub, &bot), 0);
        let TurnStatus::Done { text } = attempt(&hub, &bot, "/cuota").await else {
            panic!("sin respuesta");
        };
        assert!(
            text.contains("porque fake (principal) se quedó sin cuota"),
            "{text}"
        );
        assert_eq!(switches(&hub, &bot), 1);
    }

    #[test]
    fn handoff_keeps_the_prompt_and_says_why() {
        let text = handoff("hola", "claude", "codex", SwitchReason::UsageLimit);
        assert!(text.contains("sigue en codex porque claude llegó al límite de uso"));
        assert!(text.ends_with("\n\nhola"));
        assert_eq!(
            notice(
                "claude",
                "ollama (qwen3)",
                SwitchReason::Provider(ProviderFailure::Auth)
            ),
            "Continuado en ollama (qwen3) porque claude rechazó la cuenta (error de \
             autenticación). En el próximo turno normal se intentará de nuevo el principal."
        );
    }
}
