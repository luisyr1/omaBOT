//! Presentación exclusiva de Telegram. No decide qué se puede aprobar.

use super::*;
use crate::gateway::{TelegramLayout, telegram::render_layout};
use omabot_proto::{ApprovalEffect, ApprovalExplain};
use std::collections::{BTreeMap, BTreeSet};

const KEY: &str = "gateway.telegram.bot_icons";
const ICONS: &[&str] = &[
    "🧭", "🦊", "🐙", "🌵", "🪁", "🎨", "🐳", "🧩", "🚲", "🍋", "🐝", "🌋",
];
const ICON_COUNT: usize = ICONS.len() + ICONS.len() * ICONS.len();

fn icon(index: usize) -> String {
    if let Some(icon) = ICONS.get(index) {
        return (*icon).to_owned();
    }
    let pair = index - ICONS.len();
    format!("{}{}", ICONS[pair / ICONS.len()], ICONS[pair % ICONS.len()])
}

fn assign(icons: &mut BTreeMap<BotId, usize>, active: &[BotId]) {
    let active_ids: BTreeSet<_> = active.iter().copied().collect();
    icons.retain(|id, index| active_ids.contains(id) && *index < ICON_COUNT);
    let mut used: BTreeSet<_> = icons.values().copied().collect();
    for &id in active {
        icons.entry(id).or_insert_with(|| {
            let next = (0..ICON_COUNT)
                .find(|index| !used.contains(index))
                .unwrap_or_else(|| usize::from(id.as_bytes()[15]) % ICON_COUNT);
            used.insert(next);
            next
        });
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|&c| !c.is_control() && !omabot_proto::links::is_hidden(c))
        .collect()
}

pub(super) fn with_heading(heading: String, mut out: Outbound, quoted: bool) -> Outbound {
    if quoted || out.format == crate::gateway::TextFormat::Markdown {
        out.text = out.text.replace("\r\n", "\n").replace(
            [
                '\r', '\u{0085}', '\u{2028}', '\u{2029}', '\u{000b}', '\u{000c}',
            ],
            "\n",
        );
    }
    out.telegram = Some(TelegramLayout {
        heading,
        quote_body: quoted,
        command: None,
        code_language: None,
        link_document: false,
    });
    out
}

fn action(explain: &ApprovalExplain) -> &'static str {
    match explain.effect {
        Some(ApprovalEffect::Read) => "Leer datos",
        Some(ApprovalEffect::Execute) => "Ejecutar código del proyecto",
        Some(ApprovalEffect::Internet) => "Acceder a internet",
        Some(ApprovalEffect::Project) => "Cambiar ficheros del proyecto",
        Some(ApprovalEffect::Outside) => "Cambiar ficheros fuera del proyecto",
        _ => "Ejecutar una acción sin clasificar",
    }
}

impl Hub {
    pub(super) fn telegram_heading(&self, id: BotId) -> String {
        let index = self
            .db(|store| {
                let active: Vec<_> = store.list_bots()?.into_iter().map(|bot| bot.id).collect();
                let mut icons = store
                    .get_setting(KEY)?
                    .and_then(|json| serde_json::from_str::<BTreeMap<BotId, usize>>(&json).ok())
                    .unwrap_or_default();
                let before = icons.clone();
                assign(&mut icons, &active);
                if icons != before
                    && let Ok(json) = serde_json::to_string(&icons)
                {
                    store.put_setting(KEY, &json)?;
                }
                Ok(icons.get(&id).copied())
            })
            .ok()
            .flatten()
            .unwrap_or_else(|| usize::from(id.as_bytes()[15]) % ICONS.len());
        let name = clip(&one_line(&self.redact(&self.bot_name(id))), 64);
        format!("{} {name}", icon(index))
    }

    pub(super) fn telegram_permission(
        &self,
        q: &Question,
        explain: &ApprovalExplain,
        max: usize,
    ) -> Outbound {
        let heading = format!("{} · Permiso", self.telegram_heading(q.bot_id));
        let command = self.redact(explain.detail.as_deref().unwrap_or(&explain.request));
        let abstract_text = explain.ai_summary.as_deref().unwrap_or(&explain.summary);
        let request = explain.request.trim();
        let abstract_text = if abstract_text.trim() == request {
            String::new()
        } else if !request.is_empty() && !request.contains('`') {
            abstract_text.replace(&format!("`{request}`"), "[ver orden exacta]")
        } else {
            abstract_text.to_owned()
        };
        let concrete = one_line(&self.redact(&abstract_text));
        let action_line = if concrete.is_empty() {
            action(explain).to_owned()
        } else {
            concrete
        };
        let warnings = explain
            .warnings
            .iter()
            .map(|w| format!("⚠️ {}", one_line(&self.redact(w))))
            .collect::<Vec<_>>()
            .join("\n");
        let mut summary = format!("{action_line}\n{}", explain.risk_label());
        if explain.ai_summary.is_some() {
            summary.push_str("\nExplicación de IA, orientativa.");
        }
        let summary = if warnings.is_empty() {
            summary
        } else {
            format!("{summary}\n{warnings}")
        };
        let reason = if explain.why.is_empty() {
            "Motivo · No especificado".into()
        } else {
            format!("Motivo · {}", one_line(&self.redact(&explain.why)))
        };
        let mut details = reason;
        if !explain.parts.is_empty()
            && (explain.parts.len() != 1 || explain.parts[0] != explain.request)
        {
            let parts = explain
                .parts
                .iter()
                .map(|part| {
                    if part == &explain.request {
                        "[ver orden exacta]".to_owned()
                    } else {
                        self.redact(part)
                    }
                })
                .collect::<Vec<_>>();
            details.push_str(&format!(
                "\n\nLo que se ejecuta de verdad\n{}",
                parts.join("\n")
            ));
        }
        if !explain.touches.is_empty() {
            let targets = explain
                .touches
                .iter()
                .map(|target| self.redact(target))
                .collect::<Vec<_>>();
            details.push_str(&format!("\n\nToca · {}", targets.join(", ")));
        }
        let mut out = with_heading(heading.clone(), Outbound::plain(summary.clone()), false);
        if command.encode_utf16().count() <= 180 && !command.contains('\n') {
            if let Some(layout) = out.telegram.as_mut() {
                layout.command = Some(command);
            }
            out.expandable = Some(details);
        } else {
            out.text.push_str(
                "\nAbre los detalles si están plegados y lee la orden completa antes de decidir.",
            );
            out.expandable = Some(format!("Orden exacta\n{command}\n\n{details}"));
        }
        let (_, plain) = render_layout(&out);
        if plain.encode_utf16().count() > max {
            let text = format!(
                "{summary}\nLa orden o los detalles completos no caben aquí. Revísalos en la app antes de decidir."
            );
            out = with_heading(heading.clone(), Outbound::plain(text), false);
            if render_layout(&out).1.encode_utf16().count() > max {
                out = with_heading(
                    heading,
                    Outbound::plain(format!(
                        "{}\n{}\n⚠️ Los avisos y la orden no caben aquí. Revísalos en la app antes de decidir.",
                        action(explain),
                        explain.risk_label()
                    )),
                    false,
                );
            }
        }
        out
    }

    pub(super) fn telegram_permission_result(
        &self,
        q: &Question,
        explain: &ApprovalExplain,
    ) -> Outbound {
        let result = if q.state == QuestionState::Expired {
            "⌛ Caducado"
        } else if q.answer.as_deref() == Some("Permitir") {
            "✅ Permitido"
        } else {
            "⏹ Denegado"
        };
        with_heading(
            format!(
                "{} · {} · {result}",
                self.telegram_heading(q.bot_id),
                action(explain)
            ),
            Outbound::plain(""),
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::{Received, TurnReaction};
    use crate::hub::TurnStatus;

    const TG: GatewayKind = GatewayKind::Telegram;

    #[derive(Default)]
    struct TelegramDouble {
        sent: Mutex<Vec<Outbound>>,
        answers: Mutex<Vec<String>>,
        thinking: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl Gateway for TelegramDouble {
        fn kind(&self) -> GatewayKind {
            TG
        }

        fn max_text(&self) -> usize {
            4096
        }

        async fn send(&self, _: &str, out: &Outbound) -> GatewayResult<String> {
            let mut sent = lock(&self.sent);
            sent.push(out.clone());
            Ok(sent.len().to_string())
        }

        async fn answer_button(&self, _: &str, text: &str) -> GatewayResult<()> {
            lock(&self.answers).push(text.into());
            Ok(())
        }

        async fn react(&self, _: &str, _: &str, state: TurnReaction) -> GatewayResult<()> {
            if state == TurnReaction::Thinking {
                self.thinking.notify_one();
            }
            Ok(())
        }

        async fn whoami(&self) -> GatewayResult<String> {
            unreachable!()
        }

        async fn poll(&self, _: Option<&str>) -> GatewayResult<Vec<Received>> {
            unreachable!()
        }

        async fn edit(&self, _: &str, _: &str, _: &Outbound) -> GatewayResult<()> {
            unreachable!()
        }

        async fn delete(&self, _: &str, _: &str) -> GatewayResult<()> {
            Ok(())
        }

        async fn send_file(
            &self,
            _: &str,
            _: &str,
            _: Vec<u8>,
            _: &str,
            _: bool,
        ) -> GatewayResult<String> {
            unreachable!()
        }

        async fn fetch_file(&self, _: &RemoteFile, _: u64) -> GatewayResult<Vec<u8>> {
            unreachable!()
        }
    }

    fn paired_hub() -> (Arc<Hub>, GatewayChat) {
        let hub = Hub::for_tests();
        hub.save_gw_config(
            TG,
            &StoredConfig {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        let pair = GatewayChat {
            chat_id: "42".into(),
            user_id: "42".into(),
            name: "Prueba".into(),
            kind: GatewayChatKind::Direct,
            paired_at_ms: 1,
            bot_id: None,
            brief: false,
            last_seen_ms: None,
        };
        hub.db(|s| s.pair_gateway_chat(TG, &pair)).unwrap();
        (hub, pair)
    }

    #[tokio::test]
    async fn telegram_decisions_only_settle_their_own_card_once() {
        let (hub, pair) = paired_hub();
        let gw = TelegramDouble::default();
        let issue = async |name: &str| {
            let front = hub.test_front();
            let q = Question {
                id: QuestionId::now_v7(),
                bot_id: front.id,
                channel_id: front.channel_id,
                question: "¿Leer?".into(),
                options: vec!["Permitir".into(), "Denegar".into()],
                urgency: Default::default(),
                state: QuestionState::Pending,
                answer: None,
                created_at_ms: now_ms(),
                answered_at_ms: None,
                expires_at_ms: Some(now_ms() + 60_000),
                on_expiry: None,
                approval: Some(omabot_proto::Approval {
                    action: "tool:read".into(),
                    scope: name.into(),
                }),
                explain: Some(ApprovalExplain {
                    request: name.into(),
                    risk: omabot_proto::ApprovalRisk::Low,
                    groupable: true,
                    ..Default::default()
                }),
                grantable: false,
                granted_by: None,
                audience: QuestionAudience::Human,
                origin: None,
                secret: None,
                form: None,
            };
            hub.db(|s| s.insert_question(&q)).unwrap();
            hub.send_card(&gw, &pair.chat_id, &q, name);
            assert!(hub.deliver_next(&gw, now_ms()).await.unwrap());
            q.id
        };
        let a = issue("a.txt").await;
        let b = issue("b.txt").await;
        let cards = lock(&gw.sent).clone();
        let click = async |index: usize, label: &str, panel: &str, expected: &str| {
            let button = cards[index].buttons[0]
                .iter()
                .find(|b| b.label == label)
                .unwrap();
            hub.gateway_button(&gw, &pair, "cb", &button.data, Some(panel))
                .await;
            assert_eq!(std::mem::take(&mut *lock(&gw.answers)), [expected]);
        };
        let answer = |id| hub.question(id).unwrap().unwrap().answer;
        let inactive = CardRejection::Inactive.message();
        let accepted = "Respuesta registrada.";

        click(0, "Aprobar", "2", inactive).await;
        click(1, "Denegar", "1", inactive).await;
        assert_eq!((answer(a), answer(b)), (None, None));

        click(0, "Aprobar", "1", accepted).await;
        assert_eq!(answer(a).as_deref(), Some("Permitir"));
        assert_eq!(answer(b), None);
        click(0, "Aprobar", "1", inactive).await;
        click(0, "Denegar", "1", inactive).await;
        assert_eq!(answer(a).as_deref(), Some("Permitir"));
        assert_eq!(answer(b), None);

        click(1, "Denegar", "2", accepted).await;
        click(1, "Denegar", "2", inactive).await;
        click(1, "Aprobar", "2", inactive).await;
        assert_eq!(answer(a).as_deref(), Some("Permitir"));
        assert_eq!(answer(b).as_deref(), Some("Denegar"));
    }

    #[tokio::test]
    async fn telegram_stop_only_cancels_its_own_turn_once() {
        let (hub, pair) = paired_hub();
        let gw = Arc::new(TelegramDouble::default());
        let worker = hub.start_gateway_progress(gw.clone());
        let bot = hub.test_front().id;
        let first = hub.new_turn(bot);
        let second = hub.new_turn(bot);
        for (turn, message) in [(first, "11"), (second, "12")] {
            hub.track_gateway_progress(TG, &pair, None, message, &[turn]);
            hub.set_turn(turn, TurnStatus::Running);
            // La reacción siguiente garantiza que ya se registró el panel.
            tokio::time::timeout(Duration::from_secs(2), gw.thinking.notified())
                .await
                .unwrap();
        }
        let panels = lock(&gw.sent).clone();
        assert_eq!(panels.len(), 2);
        let stop = &panels[0].buttons[0][0];
        let second_stop = &panels[1].buttons[0][0];
        assert_eq!(stop.label, "Parar");
        assert_eq!(second_stop.label, "Parar");
        let click = async |button: &Button, panel: &str| {
            hub.gateway_button(gw.as_ref(), &pair, "cb", &button.data, Some(panel))
                .await;
        };
        click(stop, "2").await;
        assert!(!hub.turn_stopping(first) && !hub.turn_stopping(second));
        click(stop, "1").await;
        assert!(hub.turn_stopping(first) && !hub.turn_stopping(second));
        click(stop, "1").await;
        hub.set_turn(first, TurnStatus::Cancelled);
        click(stop, "1").await;
        assert!(!hub.turn_stopping(second));

        click(second_stop, "2").await;
        assert!(hub.turn_stopping(second));
        click(second_stop, "2").await;
        let accepted = "He pedido parar ese turno.";
        let stale = "Ese turno ya no se puede parar desde este botón.";
        assert_eq!(
            *lock(&gw.answers),
            [stale, accepted, stale, stale, accepted, stale]
        );
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
    }

    #[test]
    fn keeps_allocated_icons_when_reloaded_and_a_bot_is_added() {
        let a = BotId::from_u128(2);
        let b = BotId::from_u128(3);
        let c = BotId::from_u128(1);
        let mut icons = BTreeMap::new();
        assign(&mut icons, &[a, b]);
        let mut reloaded = serde_json::from_str(&serde_json::to_string(&icons).unwrap()).unwrap();
        let active: Vec<_> = (4..=36).map(BotId::from_u128).chain([c, a, b]).collect();
        assign(&mut reloaded, &active);
        assert_eq!(reloaded[&a], icons[&a]);
        assert_eq!(reloaded[&b], icons[&b]);
        assert_eq!(
            reloaded
                .values()
                .map(|&index| icon(index))
                .collect::<BTreeSet<_>>()
                .len(),
            active.len()
        );
    }
}
