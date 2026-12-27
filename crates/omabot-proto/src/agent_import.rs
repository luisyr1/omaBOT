//! Traer agentes de OpenClaw y de Hermes (#1604): canal privado del escritorio.
//!
//! La aplicación lee la carpeta y manda aquí **textos**, nunca rutas: el daemon no abre ficheros
//! por encargo de nadie. Va fuera de `Request` y de MCP, y solo se atiende a la aplicación de
//! escritorio verificada (como `crate::vault::ManagerRequest`).

use serde::{Deserialize, Serialize};

use crate::BotId;

pub const AGENT_IMPORT_CAPABILITY: &str = "agent_import_v2";

/// Textos que se revisan en una petición.
pub const MAX_IMPORT_TEXTS: usize = 1000;
/// Notas que puede traer un agente.
pub const MAX_IMPORT_NOTES: usize = 400;

/// La ruta solo se usa en el escritorio. Conserva la huella de las importaciones anteriores.
pub fn origin_id(provider: &str, folder: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(format!("{provider}:{folder}")))
}

const KEYS: &str = "Claves y sesiones: omaBOT no las abre. Conecta aquí tus cuentas de nuevo.";
const TALKS: &str = "Conversaciones y bases de datos: no se abren ni se copian.";

/// Motivo para excluir un componente antes de abrirlo o aceptar un fichero de apoyo.
pub fn private_reason(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    let ends = |all: &[&str]| all.iter().any(|end| lower.ends_with(end));
    Some(match lower.as_str() {
        "auth.json" | "auth-profiles.json" | "credentials" | "oauth" | "oauth.json" | "tokens"
        | "secrets" | "identity" | "devices" | "auth.lock" | "pairing" | "auth" | "keys"
        | "whatsapp" | "telegram" | "signal" | "browser" => KEYS,
        _ if lower.starts_with("secrets.")
            || lower.starts_with("credentials.")
            || lower.starts_with("tokens.") =>
        {
            KEYS
        }
        "sessions" | "state.db" | "state" | "logs" | "transcripts" | "history" | "agents"
        | "checkpoints" => TALKS,
        _ if lower.starts_with(".env") || ends(&[".pem", ".key", ".token"]) => KEYS,
        _ if ends(&[
            ".db", ".sqlite", ".sqlite3", ".jsonl", ".log", ".db-wal", ".db-shm",
        ]) =>
        {
            TALKS
        }
        _ => return None,
    })
}

pub fn private_skill_component(name: &str) -> bool {
    name.starts_with('.') || private_reason(name).is_some()
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentImportRequest {
    /// Antes de preparar el texto. La respuesta nunca incluye contenido.
    #[serde(rename = "agent_import_check_original")]
    CheckOriginal { text: String },
    /// Revisa textos: secretos, caracteres ocultos y órdenes sospechosas. No guarda nada.
    #[serde(rename = "agent_import_check")]
    Check {
        texts: Vec<String>,
        /// Son partes seguidas de lo mismo (las notas): se miran también juntas.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        together: bool,
    },
    /// Revisa una habilidad entera. No guarda nada.
    #[serde(rename = "agent_import_check_skill")]
    CheckSkill { skill: ImportedSkill },
    /// Lo que ya se trajo de estos orígenes y sigue existiendo.
    #[serde(rename = "agent_import_earlier")]
    Earlier { origins: Vec<String> },
    /// Crea un bot nuevo, sin permisos.
    #[serde(rename = "agent_import_create")]
    Create { agent: ImportedAgent },
    /// Añade una habilidad a la biblioteca, apagada, como parte de esa importación.
    #[serde(rename = "agent_import_add_skill")]
    AddSkill {
        import_id: String,
        skill: ImportedSkill,
    },
    /// Deshace una importación: quita lo que creó y no se ha usado ni cambiado.
    #[serde(rename = "agent_import_undo")]
    Undo { import_id: String },
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub enum Destination {
    Personality,
    Instructions,
    Memory,
    About,
}

/// Solo entre escritorio nativo y daemon. Nunca se entrega al visor.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Original {
    pub number: usize,
    pub destination: Destination,
    pub text: String,
}

impl Original {
    /// La confirmación no vale para otra copia, destino, posición ni contenido.
    pub fn confirmation(&self, origin: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(origin);
        hash.update((self.number as u64).to_le_bytes());
        hash.update([self.destination as u8]);
        hash.update(&self.text);
        format!("file:{:x}", hash.finalize())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Exposure {
    Clear,
    Review,
    Exclude,
}

/// Las ediciones de la pantalla no pueden confirmar un fichero oculto.
pub fn edit_confirmation(origin: &str, piece: &str, text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(origin);
    hash.update(piece);
    hash.update([0]);
    hash.update(text);
    format!("edit:{:x}", hash.finalize())
}

/// Lo que la persona ha elegido y corregido.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedAgent {
    /// Huella opaca calculada por el escritorio con `origin_id`.
    pub origin: String,
    /// Traer otra copia aunque ya se trajera antes.
    #[serde(default)]
    pub again: bool,
    pub name: String,
    #[serde(default)]
    pub soul: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub notes: Vec<String>,
    /// Trozos sobre la persona: quedan como propuestas en «Sobre ti».
    #[serde(default)]
    pub about: Vec<String>,
    /// La página indica las ediciones marcadas. El escritorio las vincula al
    /// contenido antes de enviarlas y añade las confirmaciones de los originales.
    #[serde(default)]
    pub confirmed: Vec<String>,
    #[serde(default)]
    pub originals: Vec<Original>,
}

impl ImportedAgent {
    pub fn bind_edits(&mut self) {
        let keys = std::mem::take(&mut self.confirmed);
        for key in keys {
            let text = match key.as_str() {
                "soul" => &self.soul,
                "instructions" => &self.instructions,
                _ => {
                    let Some((kind, index)) = key.split_once(':') else {
                        continue;
                    };
                    let values = match kind {
                        "note" => &self.notes,
                        "about" => &self.about,
                        _ => continue,
                    };
                    let Some(text) = index.parse::<usize>().ok().and_then(|i| values.get(i)) else {
                        continue;
                    };
                    text
                }
            };
            self.confirmed
                .push(edit_confirmation(&self.origin, &key, text));
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedSkill {
    pub name: String,
    /// `SKILL.md` entero.
    pub text: String,
    #[serde(default)]
    pub files: Vec<ImportedFile>,
    /// La persona la ha marcado sabiendo que podría llevar una clave.
    #[serde(default)]
    pub confirmed: bool,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ImportedFile {
    pub path: String,
    pub text: String,
}

/// Una línea que podría llevar una clave. `why` no cita su contenido.
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Doubt {
    pub line: usize,
    pub why: String,
}

/// Una parte sin confirmar: su clave (`note:3`) y el motivo.
#[derive(Clone, Deserialize, Serialize)]
pub struct DoubtfulPiece {
    pub piece: String,
    pub why: String,
}

/// Un texto revisado.
#[derive(Clone, Default, Deserialize, Serialize)]
pub struct CheckedText {
    /// Sin las líneas que parecían llevar una clave ni caracteres ocultos.
    pub text: String,
    /// Líneas quitadas porque son una clave, contando desde 1 en el texto enviado.
    #[serde(default)]
    pub secrets: Vec<usize>,
    /// Líneas que siguen en el texto y podrían llevar una clave. Hay que confirmarlas.
    #[serde(default)]
    pub doubts: Vec<Doubt>,
    /// Caracteres ocultos que se han quitado.
    #[serde(default)]
    pub hidden: usize,
    /// Por qué llama la atención. Vacío si no lo hace.
    #[serde(default)]
    pub warning: String,
    /// No se admite tal como está.
    #[serde(default)]
    pub blocked: bool,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct CheckedSkill {
    /// Nombre con el que entraría: libre en la biblioteca.
    pub name: String,
    pub description: String,
    /// Procedimiento, para leerlo.
    pub body: String,
    /// Ya hay una igual en la biblioteca.
    #[serde(default)]
    pub same: bool,
    #[serde(default)]
    pub warning: String,
    /// Dónde y por qué podría llevar una clave. Vacío si no lo parece.
    #[serde(default)]
    pub doubt: String,
    /// Por qué no se puede traer. Vacío si se puede.
    #[serde(default)]
    pub refused: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct EarlierImport {
    pub origin: String,
    pub import_id: String,
    /// `None` si el bot ya no está y solo quedan restos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    pub name: String,
    pub created_at_ms: i64,
    /// Habilidades que siguen en la biblioteca sin su bot.
    #[serde(default)]
    pub leftovers: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct KeptItem {
    pub name: String,
    pub reason: String,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AgentImportReply {
    Original {
        exposure: Exposure,
    },
    Checked {
        texts: Vec<CheckedText>,
        /// Lo que llama la atención al leerlos juntos y no en cada uno.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        together: String,
    },
    Skill {
        skill: CheckedSkill,
    },
    Earlier {
        imports: Vec<EarlierImport>,
    },
    Created {
        import_id: String,
        bot_id: BotId,
        name: String,
        notes: usize,
        about: usize,
        warnings: Vec<String>,
    },
    /// No se ha creado: hay partes que podrían llevar una clave y nadie las ha confirmado.
    Doubtful {
        pieces: Vec<DoubtfulPiece>,
    },
    SkillAdded {
        name: String,
    },
    Undone {
        removed: Vec<String>,
        kept: Vec<KeptItem>,
    },
    /// No se ha hecho. `message` es para la persona y no cita el contenido.
    Refused {
        message: String,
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
    Original,
    AgentImportRequest,
    AgentImportReply,
    ImportedAgent,
    ImportedSkill,
    ImportedFile,
    CheckedText,
    Doubt,
    DoubtfulPiece,
    CheckedSkill,
    EarlierImport,
    KeptItem
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_is_closed_and_debug_hides_the_content() {
        let raw = r#"{"type":"agent_import_check","texts":["algo privado"]}"#;
        let req: AgentImportRequest = serde_json::from_str(raw).unwrap();
        assert_eq!(serde_json::to_string(&req).unwrap(), raw);
        assert!(!format!("{req:?}").contains("privado"));
        // El daemon no admite rutas ni permisos: solo los campos de la lista.
        for bad in [
            r#"{"type":"agent_import_read","path":"/x"}"#,
            r#"{"type":"agent_import_create","agent":{"origin":"o","name":"n","path":"/x"}}"#,
            r#"{"type":"agent_import_create","agent":{"origin":"o","name":"n","capabilities":["dev"]}}"#,
        ] {
            assert!(serde_json::from_str::<AgentImportRequest>(bad).is_err());
        }
    }
}
