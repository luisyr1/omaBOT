//! Pasarelas de chat externas (#137): hablar con los bots desde otra aplicación de mensajería.
//! Telegram (#138), Slack y Discord (#214).
//!
//! El daemon es el único que habla con el servicio de fuera (sondeo largo, sin puertos
//! abiertos). Solo atiende a los chats **emparejados**: la persona pide un código en la app o
//! en la CLI y lo manda desde el chat. Todo lo demás se ignora en silencio y queda contado
//! como rechazo, sin guardar el texto.
//!
//! Aquí van los tipos del protocolo: el estado de cada pasarela, sus chats emparejados y los
//! rechazos. El token del servicio nunca viaja de vuelta: solo si está configurado.

use serde::{Deserialize, Serialize};

use crate::BotId;

/// Caracteres del código de emparejamiento.
pub const PAIRING_CODE_LEN: usize = 8;
/// Cuánto vale un código de emparejamiento (una hora).
pub const PAIRING_CODE_TTL_MS: i64 = 3_600_000;
/// Intentos fallidos de emparejar que invalidan el código pendiente.
pub const PAIRING_MAX_FAILURES: u32 = 5;
/// Rechazos que se muestran en el estado (los más recientes).
pub const MAX_GATEWAY_REJECTIONS: usize = 20;
/// Chats emparejados como mucho por pasarela.
pub const MAX_GATEWAY_CHATS: usize = 10;

/// Servicio de mensajería.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayKind {
    Telegram,
    Slack,
    Discord,
}

impl GatewayKind {
    pub const ALL: &'static [GatewayKind] = &[Self::Telegram, Self::Slack, Self::Discord];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Slack => "slack",
            Self::Discord => "discord",
        }
    }

    /// Nombre para la persona.
    pub fn label(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Slack => "Slack",
            Self::Discord => "Discord",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "telegram" | "tg" => Some(Self::Telegram),
            "slack" => Some(Self::Slack),
            "discord" => Some(Self::Discord),
            _ => None,
        }
    }
}

/// Cómo está la conexión de una pasarela.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayState {
    /// Apagada (por defecto) o sin token.
    #[default]
    Off,
    /// Arrancando o reintentando tras un fallo de red.
    Connecting,
    /// Recibiendo mensajes.
    Connected,
    /// Parada por un fallo que no se arregla solo (token rechazado, otro programa leyendo el
    /// mismo bot…): ver `detail`.
    Error,
}

impl GatewayState {
    pub fn as_str(self) -> &'static str {
        match self {
            GatewayState::Off => "off",
            GatewayState::Connecting => "connecting",
            GatewayState::Connected => "connected",
            GatewayState::Error => "error",
        }
    }
}

/// Tipo de chat del otro lado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayChatKind {
    /// Conversación privada con el bot (lo único que se admite por defecto).
    #[default]
    Direct,
    /// Grupo o supergrupo (solo si la pasarela no está en «solo privados»).
    Group,
}

impl GatewayChatKind {
    pub fn as_str(self) -> &'static str {
        match self {
            GatewayChatKind::Direct => "direct",
            GatewayChatKind::Group => "group",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "direct" => Some(GatewayChatKind::Direct),
            "group" => Some(GatewayChatKind::Group),
            _ => None,
        }
    }
}

/// Un chat emparejado: el único sitio desde el que la pasarela acepta mensajes, y solo de la
/// persona que lo emparejó (`user_id`).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayChat {
    /// Id del chat en el servicio (en Telegram, un número).
    pub chat_id: String,
    /// Quién mandó el código: en un grupo, solo sus mensajes cuentan.
    pub user_id: String,
    /// Nombre visible del chat o de la persona (para reconocerlo en la lista).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default)]
    pub kind: GatewayChatKind,
    pub paired_at_ms: i64,
    /// Bot con el que habla ahora (`/bot NOMBRE`). Sin él, el principal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// Recibe el parte diario (#356). Apagado por defecto.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub brief: bool,
    /// Último mensaje que llegó de este chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<i64>,
}

/// Remitente no autorizado: se le ignora y se cuenta. Nunca se guarda lo que escribió.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayRejection {
    pub sender_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default)]
    pub chat_kind: GatewayChatKind,
    /// Por qué se ignoró la última vez (en español, para la persona).
    pub reason: String,
    pub count: u32,
    pub first_at_ms: i64,
    pub last_at_ms: i64,
}

/// Estado de una pasarela ([`crate::Request::GatewayStatus`] y las que la cambian).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayStatus {
    pub kind: GatewayKind,
    /// Hay token guardado en el llavero (el token nunca sale del daemon).
    pub configured: bool,
    /// La persona la ha encendido. Apagada por defecto.
    pub enabled: bool,
    /// Solo conversaciones privadas (por defecto): los grupos se ignoran.
    pub dm_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mentions_only: bool,
    pub state: GatewayState,
    /// Instante desde el que el cortacircuitos de salida está abierto, aunque siga el sondeo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_paused_since_ms: Option<i64>,
    /// Detalle del estado: el último fallo, en español.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Cuenta del bot en el servicio (`@nombre`), si se conoce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default)]
    pub chats: Vec<GatewayChat>,
    /// Hay un código de emparejamiento pendiente hasta esta hora (el código no se repite).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_expires_at_ms: Option<i64>,
    /// Los últimos remitentes ignorados, del más reciente al más antiguo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<GatewayRejection>,
}

impl GatewayStatus {
    /// Estado de una pasarela sin configurar.
    pub fn off(kind: GatewayKind) -> Self {
        Self {
            kind,
            configured: false,
            enabled: false,
            dm_only: true,
            mentions_only: kind != GatewayKind::Telegram,
            state: GatewayState::Off,
            delivery_paused_since_ms: None,
            detail: None,
            account: None,
            chats: Vec::new(),
            pairing_expires_at_ms: None,
            rejected: Vec::new(),
        }
    }
}

/// Normaliza un código de emparejamiento escrito a mano: sin espacios ni guiones, en
/// mayúsculas. Devuelve `None` si no tiene la forma de uno.
pub fn normalize_pairing_code(text: &str) -> Option<String> {
    let code: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.chars().count() == PAIRING_CODE_LEN && code.chars().all(|c| c.is_ascii_alphanumeric()))
        .then_some(code)
}

/// Un código para leerlo y escribirlo: `ABCD-EFGH`.
pub fn display_pairing_code(code: &str) -> String {
    if code.len() == PAIRING_CODE_LEN && code.is_ascii() {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip() {
        for k in GatewayKind::ALL {
            assert_eq!(GatewayKind::parse(k.as_str()), Some(*k));
            assert_eq!(
                serde_json::to_string(k).unwrap(),
                format!("\"{}\"", k.as_str())
            );
        }
        assert_eq!(
            GatewayKind::parse(" Telegram "),
            Some(GatewayKind::Telegram)
        );
        assert_eq!(GatewayKind::parse("matrix"), None);
    }

    #[test]
    fn pairing_codes_are_normalized_and_displayed() {
        assert_eq!(
            normalize_pairing_code("abcd-efgh").as_deref(),
            Some("ABCDEFGH")
        );
        assert_eq!(
            normalize_pairing_code(" AB CD EF GH ").as_deref(),
            Some("ABCDEFGH")
        );
        assert_eq!(normalize_pairing_code("hola"), None);
        assert_eq!(normalize_pairing_code("ABCD-EFG!"), None);
        assert_eq!(normalize_pairing_code("ABCDEFGHI"), None);
        assert_eq!(display_pairing_code("ABCDEFGH"), "ABCD-EFGH");
    }

    #[test]
    fn requests_wire_format_and_hidden_token() {
        use crate::{Request, SecretString};
        let req: Request = serde_json::from_str(
            r#"{"type":"gateway_configure","gateway":"telegram","token":"x-y","enabled":true}"#,
        )
        .unwrap();
        let Request::GatewayConfigure {
            gateway,
            token,
            enabled,
            dm_only,
            mentions_only: _,
        } = &req
        else {
            panic!("{req:?}");
        };
        assert_eq!(*gateway, GatewayKind::Telegram);
        assert_eq!(token.as_ref().map(SecretString::expose), Some("x-y"));
        assert_eq!((*enabled, *dm_only), (Some(true), None));
        assert!(req.is_slow());
        assert!(!format!("{req:?}").contains("x-y"));
        let pair: Request =
            serde_json::from_str(r#"{"type":"gateway_pair","gateway":"telegram"}"#).unwrap();
        assert!(!pair.is_slow());
        let status: Request = serde_json::from_str(r#"{"type":"gateway_status"}"#).unwrap();
        assert_eq!(status, Request::GatewayStatus);
        let ev = crate::Event::GatewayChanged {
            gateway: Box::new(GatewayStatus::off(GatewayKind::Telegram)),
        };
        assert!(!ev.is_logged());
        assert_eq!(ev.kind(), "gateway_changed");
    }

    #[test]
    fn status_omits_empty_fields() {
        let s = GatewayStatus::off(GatewayKind::Telegram);
        let json = serde_json::to_string(&s).unwrap();
        assert!(
            !json.contains("rejected") && !json.contains("detail"),
            "{json}"
        );
        let back: GatewayStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
    }
}
