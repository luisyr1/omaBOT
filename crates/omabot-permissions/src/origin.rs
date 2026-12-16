//! Origen de un turno (#342): quién lo ha lanzado.
//!
//! Un turno que pide la persona en el chat no tiene el mismo margen que uno que lanza una
//! rutina a las tres de la mañana. El daemon apunta el origen de cada turno; las reglas de
//! permisos pueden limitarse a ciertos orígenes (`@persona`) y el puente de permisos trata
//! los turnos **desatendidos** ([`TurnOrigin::is_unattended`]) de otra forma: nunca se quedan
//! esperando a una persona que no está.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Quién ha lanzado un turno.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOrigin {
    /// La persona, con un mensaje en el chat (o respondiendo a una pregunta del bot).
    Person,
    /// Otro bot (un encargo del Coordinador, un traspaso en un grupo).
    Bot,
    /// Una rutina programada o de sucesos.
    Routine,
    /// Una ronda (#219): de solo lectura.
    Round,
    /// Un suceso de fuera: la forja (PR, CI, revisión) o, en el futuro, un webhook.
    Event,
    /// Una petición de un cliente de la API local.
    Api,
    /// La reanudación de un turno que cortó un reinicio o un límite de uso.
    Resume,
    /// Un aviso del propio daemon (el bucle del programador, el parte diario…).
    System,
}

impl TurnOrigin {
    /// Todos, en el orden en que se muestran.
    pub const ALL: [TurnOrigin; 8] = [
        TurnOrigin::Person,
        TurnOrigin::Bot,
        TurnOrigin::Routine,
        TurnOrigin::Round,
        TurnOrigin::Event,
        TurnOrigin::Api,
        TurnOrigin::Resume,
        TurnOrigin::System,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TurnOrigin::Person => "person",
            TurnOrigin::Bot => "bot",
            TurnOrigin::Routine => "routine",
            TurnOrigin::Round => "round",
            TurnOrigin::Event => "event",
            TurnOrigin::Api => "api",
            TurnOrigin::Resume => "resume",
            TurnOrigin::System => "system",
        }
    }

    /// Nombre para personas («una rutina»).
    pub fn label(self) -> &'static str {
        match self {
            TurnOrigin::Person => "la persona en el chat",
            TurnOrigin::Bot => "otro bot",
            TurnOrigin::Routine => "una rutina",
            TurnOrigin::Round => "una ronda",
            TurnOrigin::Event => "un suceso de la forja",
            TurnOrigin::Api => "la API local",
            TurnOrigin::Resume => "una reanudación",
            TurnOrigin::System => "un aviso del daemon",
        }
    }

    /// Acepta el nombre del cable y el español (`persona`, `rutina`, `forja`…).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_lowercase().as_str() {
            "person" | "persona" | "human" | "humano" => TurnOrigin::Person,
            "bot" | "bots" => TurnOrigin::Bot,
            "routine" | "rutina" => TurnOrigin::Routine,
            "round" | "ronda" => TurnOrigin::Round,
            "event" | "evento" | "suceso" | "forge" | "forja" | "webhook" => TurnOrigin::Event,
            "api" => TurnOrigin::Api,
            "resume" | "reanudacion" | "reanudación" => TurnOrigin::Resume,
            "system" | "sistema" | "daemon" => TurnOrigin::System,
            _ => return None,
        })
    }

    /// ¿Corre sin nadie delante? Rutinas, rondas, sucesos de fuera y reanudaciones: lo que
    /// pediría permiso no puede quedarse esperando a la persona.
    pub fn is_unattended(self) -> bool {
        matches!(
            self,
            TurnOrigin::Routine
                | TurnOrigin::Round
                | TurnOrigin::Event
                | TurnOrigin::Api
                | TurnOrigin::Resume
        )
    }

    /// ¿Trae contenido de fuera desde el principio (y el turno nace contaminado)?
    pub fn is_external(self) -> bool {
        matches!(self, TurnOrigin::Event | TurnOrigin::Api)
    }
}

impl fmt::Display for TurnOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
