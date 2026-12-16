//! Línea de tiempo de los bots y de las tareas (#54).
//!
//! El daemon apunta lo que hace cada bot en sus turnos: los mensajes que recibe y da, la
//! actividad de herramientas (nombre, argumentos y resultado resumidos y **redactados**), los
//! cambios de estado de su mascota, las cancelaciones y los errores, y los cambios de las
//! tareas. Cada entrada lleva la tarea activa del bot si la tenía, así que se puede leer por
//! bot ([`crate::Request::BotTimeline`]) o por tarea ([`crate::Request::TaskTimeline`]).
//!
//! Las entradas tienen un `id` creciente que sirve de cursor: se pagina hacia atrás con
//! `before`. Las nuevas (y las de herramientas cuando llega su resultado) se anuncian con el
//! evento [`crate::Event::TimelineEntry`], que no se guarda en el log de eventos.

use serde::{Deserialize, Serialize};

use crate::{
    Author, BotId, BotState, ChannelId, DispatchId, DispatchState, MessageId, TaskId, TaskState,
};

/// Entradas que devuelve una petición de línea de tiempo si no se indica `limit`.
pub const DEFAULT_TIMELINE_LIMIT: u32 = 100;
/// Máximo de entradas por petición.
pub const MAX_TIMELINE_LIMIT: u32 = 500;

/// Una entrada de la línea de tiempo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineEntry {
    /// Creciente; cursor de paginación (`before`).
    pub id: i64,
    pub ts_ms: i64,
    /// Bot al que pertenece (`None` en cambios de tareas sin bot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// Tarea activa del bot cuando ocurrió (o la tarea que cambió).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// Turno en el que ocurrió (el id de la respuesta del bot, `reply_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<MessageId>,
    /// Revisión de la entrada (#84): 0 al crearla y sube con cada actualización. Las páginas
    /// y los eventos en vivo llevan la misma; ante dos versiones de una entrada, vale la de
    /// revisión mayor, lleguen en el orden que lleguen. Falta (0) en daemons anteriores.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: i64,
    #[serde(flatten)]
    pub item: TimelineItem,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// Qué ocurrió. En el cable, `kind` y sus campos van al mismo nivel que los de la entrada.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimelineItem {
    /// Mensaje que recibe el bot (de la persona o de otro bot) o que da. `text` va resumido.
    Message {
        message_id: MessageId,
        channel_id: ChannelId,
        author: Author,
        text: String,
        /// `true` si el texto se ha recortado.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        truncated: bool,
        /// En el mensaje que abre un turno, quién lo lanzó (#342).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<crate::TurnOrigin>,
    },
    /// Uso de una herramienta. `args` y `result` van resumidos y con los secretos redactados.
    /// `result` llega después (la entrada se actualiza) y falta si el motor no lo da.
    Tool {
        tool: String,
        /// `engine` (herramienta del motor: Bash, Read…) u `omabot` (herramienta del daemon).
        source: ToolSource,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        args: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_error: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    /// La mascota cambia de estado (no se apunta `listening`, que es transitorio).
    State { state: BotState },
    /// El turno se canceló; `text` es lo que llevaba escrito (resumido).
    Cancelled {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
    /// Error del turno o aviso del daemon (redactado).
    Error { message: String },
    /// Una tarea se crea o cambia (`from`: estado anterior, si cambió).
    Task {
        title: String,
        state: TaskState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<TaskState>,
    },
    /// Un intento de la tarea (#310) se abre, se recuerda o se cierra. `summary`, resumido y
    /// redactado.
    Dispatch {
        dispatch_id: DispatchId,
        attempt: u32,
        state: DispatchState,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        summary: String,
    },
    /// Nota sobre la tarea: de progreso, de un bot con `task_note` (#363), o del daemon, como
    /// una reasignación (#365). Redactada.
    Note { text: String },
}

impl TimelineItem {
    /// Nombre corto (coincide con el `kind` serializado).
    pub fn kind(&self) -> &'static str {
        match self {
            TimelineItem::Message { .. } => "message",
            TimelineItem::Tool { .. } => "tool",
            TimelineItem::State { .. } => "state",
            TimelineItem::Cancelled { .. } => "cancelled",
            TimelineItem::Error { .. } => "error",
            TimelineItem::Task { .. } => "task",
            TimelineItem::Dispatch { .. } => "dispatch",
            TimelineItem::Note { .. } => "note",
        }
    }
}

/// De dónde sale una herramienta.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSource {
    /// Del motor (Claude Code, Codex…): leer, editar, ejecutar órdenes.
    Engine,
    /// Del daemon, por MCP (`task_update`, `bot_send`…).
    Omabot,
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn entry_wire_format_is_flat() {
        let e = TimelineEntry {
            id: 7,
            ts_ms: 1,
            bot_id: Some(Uuid::nil()),
            task_id: None,
            turn_id: None,
            rev: 0,
            item: TimelineItem::Tool {
                tool: "Bash".into(),
                source: ToolSource::Engine,
                args: "ls".into(),
                result: None,
                is_error: false,
                duration_ms: None,
            },
        };
        let s = serde_json::to_string(&e).unwrap();
        assert_eq!(
            s,
            r#"{"id":7,"ts_ms":1,"bot_id":"00000000-0000-0000-0000-000000000000","kind":"tool","tool":"Bash","source":"engine","args":"ls"}"#
        );
        assert_eq!(serde_json::from_str::<TimelineEntry>(&s).unwrap(), e);
        assert_eq!(e.item.kind(), "tool");
        let st: TimelineEntry =
            serde_json::from_str(r#"{"id":1,"ts_ms":2,"kind":"state","state":"working"}"#).unwrap();
        assert_eq!(
            st.item,
            TimelineItem::State {
                state: BotState::Working
            }
        );
        // Sin revisión (daemon anterior) vale 0; con revisión, viaja al mismo nivel.
        assert_eq!(st.rev, 0);
        let updated = TimelineEntry { rev: 3, ..e };
        let s = serde_json::to_string(&updated).unwrap();
        assert!(s.contains(r#""rev":3"#), "{s}");
        assert_eq!(serde_json::from_str::<TimelineEntry>(&s).unwrap(), updated);
    }
}
