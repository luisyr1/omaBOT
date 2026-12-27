//! Conectar una cuenta de Google y leer la agenda de hoy (#1654). Canal privado del escritorio:
//! fuera de `Request`, de los eventos y de MCP, como [`crate::vault::ManagerRequest`].
//! Protocolo y límites en `docs/protocolo-google.md`.
use serde::{Deserialize, Serialize};

use crate::{KeyringStatus, SecretString};

/// Plazo total del daemon para leer la agenda y para desconectar. La aplicación espera algo más:
/// así siempre recibe una respuesta en vez de quedarse sin saber.
pub const AGENDA_SECONDS: u64 = 75;
pub const DISCONNECT_SECONDS: u64 = 110;

pub const GOOGLE_CAPABILITY: &str = "google_calendar_connect_v1";

/// La «llave» que la persona crea en Google: un cliente OAuth de escritorio.
#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct GoogleKey {
    pub client_id: String,
    pub client_secret: SecretString,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum GoogleRequest {
    #[serde(rename = "google_status")]
    Status,
    /// Abre un recorrido nuevo. Sin llave se usa la guardada, para volver a conectar.
    #[serde(rename = "google_connect")]
    Connect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<GoogleKey>,
    },
    /// Espera a que cambie el recorrido, como mucho unos segundos, y devuelve el estado.
    #[serde(rename = "google_wait")]
    Wait,
    /// Deja el recorrido u olvida el último fallo.
    #[serde(rename = "google_cancel")]
    Cancel,
    /// La persona reconoce como suya la cuenta que se le ha enseñado.
    #[serde(rename = "google_confirm")]
    Confirm { account: String },
    #[serde(rename = "google_agenda")]
    Agenda,
    #[serde(rename = "google_disconnect")]
    Disconnect,
}

/// Motivos cerrados. Ninguno lleva texto de Google.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GoogleProblem {
    /// La persona pulsó «Cancelar» en Google.
    Cancelled,
    /// No llegó la respuesta del navegador a tiempo.
    TimedOut,
    WrongAccount,
    /// Google no reconoce el ID o el secreto.
    BadKey,
    /// Lo que se ha pegado no tiene la forma de una llave.
    InvalidKey,
    /// Falta la casilla del calendario.
    ScopeMissing,
    /// Lo impide el administrador de la organización.
    Blocked,
    /// Su proyecto no tiene activada la API de Calendar.
    ApiDisabled,
    RateLimited,
    Offline,
    /// Google falla o contesta algo que no se entiende.
    Unavailable,
    /// Venció el plazo del daemon y la operación sigue: hay que volver a mirar.
    Unfinished,
    NeedsReconnect,
    NotConnected,
    /// La persona aún no ha dicho que la cuenta es suya: no se lee nada.
    Unconfirmed,
    AlreadyConnected,
    Keyring,
    /// No se pudo guardar en la base de datos, escuchar en local o empezar.
    Local,
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
pub struct AgendaEvent {
    /// Texto ajeno, sin interpretar. `None`: sin título, o la persona solo ve que está ocupado.
    pub title: Option<String>,
    pub place: Option<String>,
    pub calendar: String,
    pub all_day: bool,
    /// Hora local `HH:MM`. `None` si es de todo el día o empezó antes de hoy.
    pub from: Option<String>,
    /// Hora local `HH:MM`. `None` si es de todo el día o sigue mañana.
    pub to: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub guests: u32,
    /// La persona contestó que no va.
    pub declined: bool,
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
pub struct GoogleAgenda {
    /// `AAAA-MM-DD` en la zona de este equipo.
    pub day: String,
    pub events: Vec<AgendaEvent>,
    /// Había más de los que se enseñan.
    pub truncated: bool,
    /// Calendarios que no se han podido leer.
    pub unread: u32,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GoogleReply {
    Disconnected,
    /// Hay un recorrido abierto. La aplicación abre `auth_url` en el navegador.
    Waiting {
        auth_url: String,
        seconds_left: u64,
    },
    Connected {
        account: String,
        /// Google ya no acepta el permiso guardado.
        needs_reconnect: bool,
        /// Además, no reconoce la llave: hace falta otra.
        needs_key: bool,
        /// Falta que la persona diga si es la suya.
        unconfirmed: bool,
        /// Número del proyecto de su llave en Google, o vacío.
        project: String,
    },
    Agenda {
        agenda: GoogleAgenda,
    },
    /// Borrado de este equipo. `revoked`: Google también lo ha retirado.
    Removed {
        revoked: bool,
    },
    Failed {
        problem: GoogleProblem,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keyring: Option<KeyringStatus>,
    },
}

macro_rules! private_debug {
    ($($name:ident),+) => {$(
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($name), "(…)"))
            }
        }
    )+};
}
private_debug!(
    GoogleKey,
    GoogleRequest,
    AgendaEvent,
    GoogleAgenda,
    GoogleReply
);
