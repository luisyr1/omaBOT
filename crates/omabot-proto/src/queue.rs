//! Hablar con un bot ocupado (#357): dirigir el turno en curso, encolar, interrumpir y la cola
//! de mensajes de cada bot.

use serde::{Deserialize, Serialize};

use crate::{Attachment, BotId, ChannelId, MessageId, TaskId};

/// Qué hacer con un mensaje si su bot está ocupado ([`crate::Request::SendMessage`]). Con el bot
/// libre, los tres empiezan un turno al momento.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SendMode {
    /// Encolar: espera a que el bot acabe (por delante de los avisos de bots y rutinas). Los
    /// mensajes seguidos al mismo bot y canal se juntan en un solo turno.
    #[default]
    Queue,
    /// Dirigir: meterlo en el turno en curso sin cancelarlo, si el motor lo admite. Si no, va a
    /// la cola y la respuesta lo dice ([`Delivery::Queued`] con `note`).
    Steer,
    /// Interrumpir: cancelar el turno en curso y atender este mensaje el primero, en la misma
    /// sesión del motor.
    Interrupt,
}

impl SendMode {
    /// Lee el modo en español o en inglés (`cola`, `dirigir`, `interrumpir`…).
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_lowercase().as_str() {
            "cola" | "encolar" | "queue" => Some(Self::Queue),
            "dirigir" | "meter" | "steer" => Some(Self::Steer),
            "interrumpir" | "interrupt" => Some(Self::Interrupt),
            _ => None,
        }
    }

    pub fn is_queue(&self) -> bool {
        matches!(self, Self::Queue)
    }
}

/// Qué se hizo con un mensaje aceptado ([`crate::Reply::MessageAccepted`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// Empieza (o espera) su propio turno, como siempre. `reply_id` es la respuesta.
    #[default]
    Started,
    /// Está en la cola del bot ([`crate::Request::ListQueue`]); aún no está en el historial.
    /// Al salir de la cola se guarda con `message_id` y la respuesta llevará `reply_id`, salvo
    /// que se junte con otros mensajes: entonces responde el turno del primero.
    Queued,
    /// Ha entrado en el turno en curso, cuyo id es `reply_id`.
    Steered,
}

impl Delivery {
    pub fn is_started(&self) -> bool {
        matches!(self, Self::Started)
    }
}

/// De quién es lo que espera en la cola de un bot. Lo de la persona pasa por delante.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueOrigin {
    /// Mensaje de la persona: se puede editar o quitar.
    Human,
    /// Mensaje de otro bot.
    Bot,
    /// Petición de la API local.
    Api,
    /// Aviso de omaBOT (rutinas, PR, revisiones…).
    System,
}

/// Lo que espera turno en un bot, en orden ([`crate::Reply::Queue`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedMessage {
    /// Id del elemento: el `reply_id` que llevará su respuesta (en los de la persona) o el id
    /// del turno que espera (en los demás).
    pub id: MessageId,
    pub bot_id: BotId,
    pub channel_id: ChannelId,
    pub origin: QueueOrigin,
    /// Texto completo (los de la persona) o un extracto (los demás).
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Mensaje al que responde (#382), si responde a uno.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<MessageId>,
    pub created_at_ms: i64,
    /// Pidió interrumpir: va el primero.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub urgent: bool,
    /// Se puede editar ([`crate::Request::EditQueued`]): solo los de la persona.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
}

/// Lo que se ha parado (#358, [`crate::Reply::Stopped`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StopSummary {
    /// Turnos cancelados (en marcha y en cola), los parados en cascada incluidos.
    #[serde(default)]
    pub turn_ids: Vec<MessageId>,
    /// Bots a los que se les ha parado el turno en curso (sin los de la cascada).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bots: Vec<BotId>,
    /// Turnos en marcha de otros bots parados en cascada: los había puesto en marcha lo que se
    /// paró.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cascaded: u32,
    /// Mensajes en cola descartados: los había encargado lo que se paró.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dropped: u32,
    /// Mensajes de la persona en cola que se quedan (se atienden después).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub kept: u32,
    /// Tareas que han quedado paradas (`stopped`): se retoman con
    /// [`crate::Request::ResumeTask`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<TaskId>,
    /// Peticiones de permiso de los turnos parados que se han cerrado (denegadas).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub permissions: u32,
    /// «Parar todo»: las rutinas y las rondas quedan en pausa hasta reanudar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl StopSummary {
    /// ¿No había nada que parar?
    pub fn is_empty(&self) -> bool {
        self.turn_ids.is_empty() && self.tasks.is_empty() && self.permissions == 0
    }

    /// Resumen para personas, sin nombres (p. ej. «Parado. En cascada: 2 turnos; descartados
    /// 1 mensaje en cola; tus 2 mensajes en cola siguen.»).
    pub fn describe(&self) -> String {
        let text = self.describe_turns();
        if self.paused {
            format!(
                "{text} Rutinas y rondas en pausa hasta que reanudes (/reanudar u omabot \
                 reanudar)."
            )
        } else {
            text
        }
    }

    fn describe_turns(&self) -> String {
        if self.is_empty() {
            return if self.kept > 0 {
                format!(
                    "No había nada en marcha que parar; {} en cola {}.",
                    plural(self.kept as usize, "mensaje tuyo", "mensajes tuyos"),
                    if self.kept == 1 { "sigue" } else { "siguen" }
                )
            } else {
                "No había nada en marcha que parar.".to_owned()
            };
        }
        let mut parts = Vec::new();
        if self.cascaded > 0 {
            parts.push(format!(
                "en cascada, {}",
                plural(
                    self.cascaded as usize,
                    "turno de otro bot",
                    "turnos de otros bots"
                )
            ));
        }
        if self.dropped > 0 {
            parts.push(format!(
                "{} en cola",
                plural(
                    self.dropped as usize,
                    "mensaje encargado descartado",
                    "mensajes encargados descartados"
                )
            ));
        }
        if !self.tasks.is_empty() {
            parts.push(format!(
                "{} (se puede retomar)",
                plural(self.tasks.len(), "tarea parada", "tareas paradas")
            ));
        }
        if self.permissions > 0 {
            parts.push(plural(
                self.permissions as usize,
                "petición de permiso cerrada",
                "peticiones de permiso cerradas",
            ));
        }
        if self.kept > 0 {
            parts.push(format!(
                "{} en cola {}",
                plural(self.kept as usize, "mensaje tuyo", "mensajes tuyos"),
                if self.kept == 1 { "sigue" } else { "siguen" }
            ));
        }
        if parts.is_empty() {
            "Parado.".to_owned()
        } else {
            format!("Parado: {}.", parts.join("; "))
        }
    }
}

/// Mensajes que caben en la cola de un bot (los de la persona).
pub const MAX_QUEUED_PER_BOT: usize = 50;

/// Frases que, como mensaje completo a un bot, lo paran al momento sin pasar por la cola ni
/// llegar al motor (#358): su turno en curso y, en cascada, lo que encargó.
pub const STOP_PHRASES: &[&str] = &[
    "para", "para ya", "páralo", "paralo", "parar", "stop", "detente", "basta", "cancela",
    "cancelar", "/stop", "/para", "/parar",
];

/// Frases que, como mensaje completo en cualquier chat, paran todos los turnos en marcha de
/// todos los bots (#358).
pub const STOP_ALL_PHRASES: &[&str] = &[
    "/parar todo",
    "/para todo",
    "parar todo",
    "para todo",
    "páralo todo",
    "paralo todo",
    "/stop all",
    "stop all",
    "/stop todo",
];

/// Frases que, como mensaje completo, reanudan las rutinas y las rondas que dejó en pausa
/// «parar todo» (#358).
pub const RESUME_PHRASES: &[&str] = &["/reanudar", "reanudar", "reanuda", "/resume"];

/// Texto normalizado para comparar con las frases: sin mayúsculas, sin espacios de sobra ni
/// signos de exclamación o puntos alrededor.
fn normalize(text: &str) -> String {
    text.trim()
        .trim_matches(|c: char| matches!(c, '¡' | '!' | '.' | '…'))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// ¿Es `text`, entero, una orden de parar? No distingue mayúsculas, espacios ni signos de
/// exclamación o puntos alrededor.
pub fn is_stop_phrase(text: &str) -> bool {
    STOP_PHRASES.contains(&normalize(text).as_str())
}

/// ¿Es `text`, entero, una orden de reanudar ([`RESUME_PHRASES`])?
pub fn is_resume_phrase(text: &str) -> bool {
    RESUME_PHRASES.contains(&normalize(text).as_str())
}

/// ¿Es `text`, entero, una orden de parar todo ([`STOP_ALL_PHRASES`])?
pub fn is_stop_all_phrase(text: &str) -> bool {
    STOP_ALL_PHRASES.contains(&normalize(text).as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_phrases_are_whole_messages() {
        for t in ["para", "¡Para!", " STOP ", "para ya.", "Detente", "/stop"] {
            assert!(is_stop_phrase(t), "{t}");
        }
        for t in [
            "para el build y sigue",
            "no pares",
            "stop it now",
            "",
            "/parar todo",
        ] {
            assert!(!is_stop_phrase(t), "{t}");
        }
        assert!(is_stop_phrase("/parar"));
        assert!(is_resume_phrase(" /Reanudar "));
        assert!(!is_resume_phrase("reanudar la tarea"));
        for t in ["/parar todo", " /Parar   TODO ", "¡para todo!", "/stop all"] {
            assert!(is_stop_all_phrase(t), "{t}");
        }
        for t in ["/parar", "para todo el build", "stop"] {
            assert!(!is_stop_all_phrase(t), "{t}");
        }
    }

    #[test]
    fn stop_summary_reads_well() {
        assert_eq!(
            StopSummary::default().describe(),
            "No había nada en marcha que parar."
        );
        let s = StopSummary {
            turn_ids: vec![MessageId::nil(); 3],
            cascaded: 2,
            dropped: 1,
            kept: 2,
            ..Default::default()
        };
        assert_eq!(
            s.describe(),
            "Parado: en cascada, 2 turnos de otros bots; 1 mensaje encargado descartado en \
             cola; 2 mensajes tuyos en cola siguen."
        );
        let all = StopSummary {
            paused: true,
            ..Default::default()
        };
        assert!(
            all.describe()
                .ends_with("en pausa hasta que reanudes (/reanudar u omabot reanudar).")
        );
        let json = serde_json::to_string(&StopSummary::default()).unwrap();
        assert_eq!(json, r#"{"turn_ids":[]}"#);
    }

    #[test]
    fn modes_parse_in_both_languages() {
        assert_eq!(SendMode::parse("dirigir"), Some(SendMode::Steer));
        assert_eq!(SendMode::parse("Interrumpir"), Some(SendMode::Interrupt));
        assert_eq!(SendMode::parse("queue"), Some(SendMode::Queue));
        assert_eq!(SendMode::parse("ya"), None);
        assert_eq!(
            serde_json::to_string(&SendMode::Steer).unwrap(),
            r#""steer""#
        );
    }
    #[test]
    fn old_clients_and_daemons_still_understand_each_other() {
        use crate::{Reply, Request};
        // Sin `mode`: encolar. Sin `delivery`: turno propio.
        let req: Request =
            serde_json::from_str(r#"{"type":"send_message","channel":"general","text":"hola"}"#)
                .unwrap();
        assert!(matches!(
            req,
            Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                mode: SendMode::Queue,
                ..
            }
        ));
        let id = uuid::Uuid::nil();
        let reply = Reply::MessageAccepted {
            message_id: id,
            channel_id: id,
            bot_id: id,
            reply_id: id,
            responders: vec![],
            delivery: Delivery::Started,
            note: None,
        };
        let line = serde_json::to_string(&reply).unwrap();
        assert!(
            !line.contains("delivery") && !line.contains("note"),
            "{line}"
        );
        let queued = Reply::MessageAccepted {
            message_id: id,
            channel_id: id,
            bot_id: id,
            reply_id: id,
            responders: vec![],
            delivery: Delivery::Queued,
            note: Some("x".into()),
        };
        let line = serde_json::to_string(&queued).unwrap();
        assert!(line.contains(r#""delivery":"queued""#), "{line}");
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), queued);
        let req = Request::EditQueued {
            id,
            text: "nuevo".into(),
        };
        let line = serde_json::to_string(&req).unwrap();
        assert!(line.contains(r#""type":"edit_queued""#), "{line}");
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), req);
        let ev = crate::Event::QueueChanged {
            bot_id: id,
            items: vec![],
        };
        assert_eq!(ev.kind(), "queue_changed");
        assert!(!ev.is_logged());
    }
}
