use serde::{Deserialize, Serialize};

/// Usos del motor auxiliar. Los que toman decisiones exigen elección explícita
/// o el ajuste de arranque, nunca heredan la elección general de Ajustes.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UtilityUse {
    General,
    Explanation,
    Compaction,
    Title,
    Memory,
    Group,
    Goal,
    Permission,
}

impl UtilityUse {
    pub const ALL: [Self; 8] = [
        Self::General,
        Self::Explanation,
        Self::Compaction,
        Self::Title,
        Self::Memory,
        Self::Group,
        Self::Goal,
        Self::Permission,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Explanation => "explanation",
            Self::Compaction => "compaction",
            Self::Title => "title",
            Self::Memory => "memory",
            Self::Group => "group",
            Self::Goal => "goal",
            Self::Permission => "permission",
        }
    }

    pub fn decides(self) -> bool {
        matches!(self, Self::Goal | Self::Permission)
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UtilityChoice {
    #[default]
    Inherit,
    None,
    Engine {
        entry: String,
    },
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UtilityModel {
    pub usage: UtilityUse,
    pub choice: UtilityChoice,
    pub effective: Option<String>,
    pub warning: Option<String>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UtilityModels {
    pub environment: Option<String>,
    pub models: Vec<UtilityModel>,
}
