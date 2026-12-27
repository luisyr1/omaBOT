//! Preguntas de los bots a la persona (`ask_human`): decisiones que solo puede tomar ella.
//!
//! Se guardan en el store, así que una pregunta pendiente sobrevive a un reinicio del daemon.
//!
//! Cada pregunta caduca (`expires_at_ms`): si nadie responde a tiempo se resuelve sola con la
//! respuesta segura (`on_expiry`, un «no») y pasa a `expired` (#210). Las aprobaciones
//! repetibles (`approval`, con acción y alcance) admiten «permitir para esta sesión»: una
//! concesión ([`Grant`]) que da por aprobadas las siguientes iguales del mismo bot.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{BotId, ChannelId};

pub type QuestionId = Uuid;
pub type GrantId = Uuid;

/// Cuánto corre prisa la respuesta (las UIs pueden destacarla más o menos).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    High,
}

impl Urgency {
    pub fn as_str(self) -> &'static str {
        match self {
            Urgency::Low => "low",
            Urgency::Normal => "normal",
            Urgency::High => "high",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "low" => Urgency::Low,
            "normal" => Urgency::Normal,
            "high" => Urgency::High,
            _ => return None,
        })
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionState {
    Pending,
    Answered,
    /// Nadie respondió a tiempo: se resolvió con la respuesta segura (`on_expiry`).
    Expired,
}

impl QuestionState {
    pub fn as_str(self) -> &'static str {
        match self {
            QuestionState::Pending => "pending",
            QuestionState::Answered => "answered",
            QuestionState::Expired => "expired",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => QuestionState::Pending,
            "answered" => QuestionState::Answered,
            "expired" => QuestionState::Expired,
            _ => return None,
        })
    }
}

/// A quién se le pregunta. La persona puede responder siempre; con `coordinator`, además
/// el Coordinador (`question_answer`), que recibe un aviso (`ask_coordinator`, #310).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionAudience {
    #[default]
    Human,
    Coordinator,
}

impl QuestionAudience {
    pub fn as_str(self) -> &'static str {
        match self {
            QuestionAudience::Human => "human",
            QuestionAudience::Coordinator => "coordinator",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "human" => QuestionAudience::Human,
            "coordinator" => QuestionAudience::Coordinator,
            _ => return None,
        })
    }

    pub fn is_human(&self) -> bool {
        *self == QuestionAudience::Human
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: QuestionId,
    /// Bot que pregunta.
    pub bot_id: BotId,
    /// Canal donde conviene mostrarla (el directo del bot; el del principal es `#general`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    pub question: String,
    /// Respuestas sugeridas (botones en las UIs). La persona puede responder otra cosa.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default)]
    pub urgency: Urgency,
    pub state: QuestionState,
    /// La respuesta de la persona o, si ha caducado, la respuesta segura con la que se
    /// resolvió.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    pub created_at_ms: i64,
    /// Cuándo se respondió o caducó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at_ms: Option<i64>,
    /// Cuándo caduca si sigue pendiente. `None` solo en preguntas anteriores a #210.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    /// Resultado si caduca: «Sin respuesta» para `ask_coordinator` (también si se escala)
    /// y la respuesta segura (nunca un «sí») para `ask_human`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_expiry: Option<String>,
    /// Qué aprueba, si es una aprobación repetible (misma acción y alcance).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
    /// Admite «permitir para esta sesión». Nunca en lo que las reglas prohíben conceder
    /// (fusionar, por ejemplo) ni en los planes de `plan_issues`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grantable: bool,
    /// Respondida sola, sin preguntar, por esta concesión de sesión.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_by: Option<GrantId>,
    /// A quién va (la persona, por defecto, o el Coordinador). Se omite si es la persona.
    #[serde(default, skip_serializing_if = "QuestionAudience::is_human")]
    pub audience: QuestionAudience,
    /// Petición de un secreto (`secret_request`, #340): las UIs piden el valor con un campo
    /// enmascarado y lo mandan con `provide_secret`, que lo guarda en el llavero. No se
    /// responde con `answer_question` salvo para negarse. Nunca lleva el valor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<crate::SecretAsk>,
    /// Origen del turno en el que se hizo (#342): la tarjeta de aprobación lo enseña. Sin él,
    /// fuera de un turno o anterior a #342.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<crate::TurnOrigin>,
    /// Explicación de una petición de permiso del motor (#341): la petición entera, qué hace,
    /// qué toca, el riesgo, por qué se pregunta y la regla que se podría crear. Sin ella, una
    /// pregunta normal o anterior a #341.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explain: Option<ApprovalExplain>,
    /// Pregunta rica (#380): selección múltiple, varias preguntas por pasos o un formulario
    /// con valores por defecto. `question` lleva además una versión en texto de los campos, así
    /// que un cliente que no conoce `form` la enseña y la responde como texto libre; los que lo
    /// conocen enseñan `form.prompt` y los campos, y responden con `answer_form`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<QuestionForm>,
}

/// Tipo de un campo de formulario (#380).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormFieldKind {
    /// Texto libre (una línea).
    #[default]
    Text,
    /// Una de las opciones.
    Choice,
    /// Varias de las opciones (ninguna, si el campo es opcional).
    Multi,
}

impl FormFieldKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FormFieldKind::Text => "text",
            FormFieldKind::Choice => "choice",
            FormFieldKind::Multi => "multi",
        }
    }
}

/// Un campo de un formulario o un paso (#380).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormField {
    /// Clave del valor en la respuesta (`[a-z0-9_]`, única en el formulario).
    pub id: String,
    /// Lo que se pregunta en ese campo.
    pub label: String,
    #[serde(default)]
    pub kind: FormFieldKind,
    /// Opciones de `choice` y `multi`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// Valor por defecto: el texto, la opción elegida o las marcadas. La persona lo ve ya
    /// puesto y lo puede cambiar; si responde sin tocarlo, vale este.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default: Vec<String>,
    /// Se puede dejar vacío.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// En `choice` y `multi`, admite además una respuesta propia que no está en las opciones.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other: bool,
}

/// Valores de un formulario: id del campo → lo respondido (una cadena en `text` y `choice`,
/// las marcadas en `multi`).
pub type FormValues = std::collections::BTreeMap<String, Vec<String>>;

/// Formulario de una pregunta rica (#380).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionForm {
    /// La pregunta tal como la escribió el bot, sin la versión en texto de los campos.
    pub prompt: String,
    pub fields: Vec<FormField>,
    /// Un campo por pantalla, con «Siguiente» y «Atrás», en vez de todos a la vez.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steps: bool,
    /// El cliente puede cerrar este formulario opcional enviándolo vacío.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skippable: bool,
    /// Lo respondido con `answer_form`, ya con los valores por defecto puestos. Falta si sigue
    /// pendiente, si caducó o si se respondió como texto libre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<FormValues>,
}

/// Campos de un formulario, como mucho.
pub const MAX_FORM_FIELDS: usize = 12;
/// Opciones de un campo, como mucho.
pub const MAX_FORM_OPTIONS: usize = 20;
/// Caracteres de un id de campo, de una etiqueta y de un valor u opción.
pub const MAX_FORM_ID_CHARS: usize = 40;
pub const MAX_FORM_LABEL_CHARS: usize = 300;
pub const MAX_FORM_VALUE_CHARS: usize = 1000;

impl FormField {
    /// Sus opciones, o una respuesta propia si las admite.
    fn accepts(&self, v: &str) -> bool {
        self.other || self.options.iter().any(|o| o == v)
    }
}

impl QuestionForm {
    /// Comprueba que el formulario está bien hecho: campos con id único y válido, opciones en
    /// los de elegir y valores por defecto que encajan.
    pub fn validate(&self) -> Result<(), String> {
        if self.fields.is_empty() {
            return Err("el formulario no tiene campos".into());
        }
        if self.fields.len() > MAX_FORM_FIELDS {
            return Err(format!("como mucho {MAX_FORM_FIELDS} campos"));
        }
        if self.skippable
            && self
                .fields
                .iter()
                .any(|f| !f.optional || !f.default.is_empty())
        {
            return Err("un formulario que se puede saltar solo tiene campos opcionales sin valor por defecto".into());
        }
        let mut seen = std::collections::HashSet::new();
        for f in &self.fields {
            let id_ok = !f.id.is_empty()
                && f.id.chars().count() <= MAX_FORM_ID_CHARS
                && f.id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !id_ok {
                return Err(format!(
                    "id de campo «{}» inválido: minúsculas, cifras y «_», {MAX_FORM_ID_CHARS} como mucho",
                    f.id
                ));
            }
            if !seen.insert(f.id.as_str()) {
                return Err(format!("el campo «{}» está repetido", f.id));
            }
            if f.label.trim().is_empty() || f.label.chars().count() > MAX_FORM_LABEL_CHARS {
                return Err(format!(
                    "el campo «{}» necesita una etiqueta de {MAX_FORM_LABEL_CHARS} caracteres como mucho",
                    f.id
                ));
            }
            match f.kind {
                FormFieldKind::Text if !f.options.is_empty() => {
                    return Err(format!(
                        "el campo «{}» es de texto: no lleva opciones (usa choice o multi)",
                        f.id
                    ));
                }
                FormFieldKind::Choice | FormFieldKind::Multi if f.options.len() < 2 => {
                    return Err(format!("el campo «{}» necesita al menos 2 opciones", f.id));
                }
                _ => {}
            }
            if f.options.len() > MAX_FORM_OPTIONS {
                return Err(format!(
                    "el campo «{}» tiene más de {MAX_FORM_OPTIONS} opciones",
                    f.id
                ));
            }
            let mut opts = std::collections::HashSet::new();
            for o in &f.options {
                if o.trim().is_empty()
                    || o.chars().count() > MAX_FORM_LABEL_CHARS
                    || o.contains(['\n', '\r'])
                    || !opts.insert(o.as_str())
                {
                    return Err(format!(
                        "las opciones del campo «{}» son líneas distintas y no vacías",
                        f.id
                    ));
                }
            }
            if !f.default.is_empty() {
                check_value(f, &f.default)
                    .map_err(|e| format!("valor por defecto de «{}»: {e}", f.id))?;
            }
        }
        Ok(())
    }

    /// Lo respondido con los valores por defecto puestos en lo que falta, comprobado contra
    /// los campos. Un campo que no se manda vale su valor por defecto; uno obligatorio sin
    /// valor ni defecto es un error. Así, un formulario con valores por defecto se responde
    /// en un paso mandando solo lo que cambia (o nada).
    pub fn fill(&self, values: &FormValues) -> Result<FormValues, String> {
        for k in values.keys() {
            if !self.fields.iter().any(|f| &f.id == k) {
                return Err(format!("el formulario no tiene ningún campo «{k}»"));
            }
        }
        let mut out = FormValues::new();
        for f in &self.fields {
            let given: Vec<String> = match values.get(&f.id) {
                Some(v) => v
                    .iter()
                    .map(|x| x.trim().to_owned())
                    .filter(|x| !x.is_empty())
                    .collect(),
                None => f.default.clone(),
            };
            if given.is_empty() {
                if !f.optional {
                    return Err(format!("falta «{}»", f.label));
                }
            } else {
                check_value(f, &given).map_err(|e| format!("«{}»: {e}", f.label))?;
            }
            out.insert(f.id.clone(), given);
        }
        Ok(out)
    }

    /// Respuesta en texto de unos valores ya rellenos: una línea «etiqueta: valor» por campo.
    /// Es lo que se guarda como `answer` y lo que lee el bot.
    pub fn answer_text(&self, values: &FormValues) -> String {
        self.fields
            .iter()
            .map(|f| {
                let v = values.get(&f.id).map(|v| v.join(", ")).unwrap_or_default();
                let v = if v.is_empty() { "(nada)".to_owned() } else { v };
                format!("{}: {v}", f.label.trim())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Versión en texto de los campos, para los clientes que no conocen `form` (y la CLI):
    /// va en `question` detrás de `prompt`.
    pub fn fallback_text(&self) -> String {
        let mut s = String::new();
        for (i, f) in self.fields.iter().enumerate() {
            let kind = match f.kind {
                FormFieldKind::Text => "texto".to_owned(),
                FormFieldKind::Choice => format!("una de: {}", f.options.join(" · ")),
                FormFieldKind::Multi => format!("varias de: {}", f.options.join(" · ")),
            };
            s.push_str(&format!("{}. {} ({kind}", i + 1, f.label.trim()));
            if f.other && f.kind != FormFieldKind::Text {
                s.push_str(", u otra cosa");
            }
            s.push(')');
            if !f.default.is_empty() {
                s.push_str(&format!(" [por defecto: {}]", f.default.join(", ")));
            } else if f.optional {
                s.push_str(" [opcional]");
            }
            s.push('\n');
        }
        if self.skippable {
            s.push_str("Responde en la app o por campos. Para saltar, escribe «Saltar».");
        } else {
            s.push_str("Responde en la app o con un texto que conteste a cada punto.");
        }
        s
    }
}

/// ¿Encaja `v` (ya sin vacíos) en el campo `f`?
fn check_value(f: &FormField, v: &[String]) -> Result<(), String> {
    if v.iter()
        .any(|x| x.chars().count() > MAX_FORM_VALUE_CHARS || x.contains(['\n', '\r']))
    {
        return Err(format!(
            "cada valor es una línea de {MAX_FORM_VALUE_CHARS} caracteres como mucho"
        ));
    }
    match f.kind {
        FormFieldKind::Text | FormFieldKind::Choice if v.len() > 1 => {
            Err("admite un solo valor".into())
        }
        FormFieldKind::Choice | FormFieldKind::Multi => match v.iter().find(|x| !f.accepts(x)) {
            Some(x) => Err(format!("«{x}» no es una de las opciones")),
            None => {
                let mut seen = std::collections::HashSet::new();
                if v.iter().all(|x| seen.insert(x)) {
                    Ok(())
                } else {
                    Err("hay valores repetidos".into())
                }
            }
        },
        FormFieldKind::Text => Ok(()),
    }
}

/// Una aprobación de alta prioridad no es necesariamente inminente.
pub fn approval_expiring_soon(expires_at_ms: Option<i64>, now_ms: i64) -> bool {
    expires_at_ms.is_some_and(|expiry| (1..=60_000).contains(&expiry.saturating_sub(now_ms)))
}

/// Riesgo de lo que se aprueba (#341), del menor al mayor.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalRisk {
    /// Lee o cambia poco y se deshace fácil.
    #[default]
    Low,
    /// Cambia ficheros, procesos o va a la red.
    Medium,
    /// Irreversible, con privilegios, publica fuera o no se ve entero.
    High,
}

impl ApprovalRisk {
    pub fn as_str(self) -> &'static str {
        match self {
            ApprovalRisk::Low => "low",
            ApprovalRisk::Medium => "medium",
            ApprovalRisk::High => "high",
        }
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            ApprovalRisk::Low => "bajo",
            ApprovalRisk::Medium => "medio",
            ApprovalRisk::High => "alto",
        }
    }
}

/// Efecto principal que conoce el daemon. El detalle conserva los efectos secundarios.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalEffect {
    Read,
    Execute,
    Internet,
    Project,
    Outside,
    Unknown,
}

impl ApprovalEffect {
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "Solo lee",
            Self::Execute => "Ejecuta código del proyecto",
            Self::Internet => "Usa internet",
            Self::Project => "Cambia ficheros del proyecto",
            Self::Outside => "Cambia ficheros fuera del proyecto",
            Self::Unknown => "No se sabe",
        }
    }
}

pub const UNKNOWN_APPROVAL_SUMMARY: &str = "omaBOT no sabe explicar esta orden.";

/// Explicación de una petición de permiso del motor (#341). Los textos llegan redactados y
/// con los caracteres invisibles o bidi marcados como `⟦U+202E⟧`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalExplain {
    /// Herramienta del motor (`Bash`, `Edit`, `WebFetch`…).
    pub tool: String,
    /// La petición entera, sin recortar: la orden de shell, el fichero o la URL.
    pub request: String,
    /// Parámetros adicionales para la tarjeta, redactados y con aviso si se recortan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Qué hace la petición en castellano llano, sin necesidad de leer la orden exacta.
    pub summary: String,
    /// Lo que de verdad se ejecuta, ya sin envoltorios (`env`, `sudo`, `sh -c`…), una orden
    /// por elemento.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    /// Ficheros o rutas que escribe, borra o mueve.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub touches: Vec<String>,
    #[serde(default)]
    pub risk: ApprovalRisk,
    /// Los clientes antiguos conservan el riesgo conservador de `risk`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unclassified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<ApprovalEffect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Texto orientativo, sin autoridad sobre ningún otro campo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_summary: Option<String>,
    /// Avisos (irreversible, con privilegios, envía datos fuera, no se puede leer entera…).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Por qué se pregunta (ninguna regla lo permite, una regla `ask`, el suelo…).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// Regla `allow` más amplia que la persona puede crear con «siempre» (#345), p. ej.
    /// `Bash(cargo test:*)`. Solo esa: el daemon no acepta otra.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_rule: Option<String>,
    /// Se puede aprobar junto con otras iguales (`answer_questions`, «Aprobar las N», #345).
    /// Nunca: una ruta protegida o lo que pregunta el suelo, caracteres ocultos, un turno
    /// contaminado, una orden envuelta, anidada, opaca o que no se lee entera, ni riesgo alto.
    /// Esas se aprueban de una en una; denegarlas en grupo sí se puede.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub groupable: bool,
    /// Qué le pide el bot a la página en un `WebFetch`, recortado si es largo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Carpeta del turno en la que se pide una orden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Qué admite fuera de la app, calculado con la entrada original (#92). Las UIs leen
    /// `AttentionItem.quick`, que añade el estado de la pregunta.
    #[serde(default, skip_serializing_if = "crate::QuickAnswer::is_open")]
    pub quick: crate::QuickAnswer,
    /// Turno que originó esta petición. La app solo agrupa aprobaciones con el mismo turno;
    /// falta en preguntas anteriores o creadas fuera de un turno.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<crate::MessageId>,
}

impl ApprovalExplain {
    /// Frase que abre la tarjeta y, si no es del daemon, quién la dice. En una orden que
    /// omaBOT no sabe explicar manda la frase del propio bot, que sabe qué pretende; el riesgo,
    /// los avisos y la orden exacta siguen saliendo del daemon.
    pub fn lead(&self) -> (&str, Option<&'static str>) {
        // Solo hay `ai_summary` si el bot no se ha explicado en el idioma de la persona.
        match (&self.ai_summary, &self.description) {
            (Some(text), _) => (text, Some("Explicación de IA, orientativa")),
            (None, Some(text)) if self.unclassified => {
                (text, Some("Lo dice el bot; omaBOT no lo ha comprobado"))
            }
            _ => (&self.summary, None),
        }
    }

    pub fn risk_label(&self) -> String {
        if self.unclassified {
            "Sin clasificar".into()
        } else {
            format!("Riesgo {}", self.risk.label())
        }
    }
}

#[cfg(test)]
mod approval_wire_tests {
    use super::*;
    use crate::Event;
    use serde_json::json;

    #[test]
    fn the_bot_phrase_leads_only_when_the_daemon_cannot_explain() {
        let mut e = ApprovalExplain {
            summary: "Resumen del daemon.".into(),
            description: Some("Frase del bot.".into()),
            ..ApprovalExplain::default()
        };
        assert_eq!(e.lead(), ("Resumen del daemon.", None));
        e.unclassified = true;
        assert_eq!(e.lead().0, "Frase del bot.");
        assert!(
            e.lead()
                .1
                .is_some_and(|c| c.contains("no lo ha comprobado"))
        );
        e.ai_summary = Some("Frase de IA.".into());
        assert_eq!(e.lead().0, "Frase de IA.");
    }

    // Proyección de los dos deserializadores anteriores, sin los campos nuevos.
    #[derive(Deserialize)]
    struct LegacyExplain {
        risk: ApprovalRisk,
        summary: String,
    }

    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum LegacyEvent {
        QuestionAsked {},
        #[serde(other)]
        Unknown,
    }

    #[test]
    fn older_clients_decode_cards_and_ignore_the_late_event() {
        let current = ApprovalExplain {
            risk: ApprovalRisk::Medium,
            unclassified: true,
            effect: Some(ApprovalEffect::Unknown),
            summary: UNKNOWN_APPROVAL_SUMMARY.into(),
            turn_id: Some(Uuid::nil()),
            ..Default::default()
        };
        let legacy: LegacyExplain =
            serde_json::from_value(serde_json::to_value(current).unwrap()).unwrap();
        assert_eq!(legacy.risk, ApprovalRisk::Medium);
        assert_eq!(legacy.summary, UNKNOWN_APPROVAL_SUMMARY);
        let old: ApprovalExplain = serde_json::from_value(json!({
            "risk": "low", "summary": "Resumen anterior", "tool": "Bash", "request": "ls"
        }))
        .unwrap();
        assert!(old.turn_id.is_none());
        assert!(!old.unclassified && old.effect.is_none() && old.ai_summary.is_none());
        let current = ApprovalExplain {
            turn_id: Some(Uuid::nil()),
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_value::<ApprovalExplain>(serde_json::to_value(current).unwrap())
                .unwrap()
                .turn_id,
            Some(Uuid::nil())
        );
        let event = serde_json::to_value(Event::QuestionExplanation {
            question_id: Uuid::nil(),
            summary: "Consulta datos.".into(),
        })
        .unwrap();
        assert!(matches!(
            serde_json::from_value(event).unwrap(),
            LegacyEvent::Unknown
        ));
    }
}

/// Tipo de una aprobación repetible: dos preguntas del mismo bot con la misma acción y el
/// mismo alcance son «la misma» a efectos de una concesión de sesión.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Approval {
    /// Acción o herramienta que se aprueba (`deploy_preview`, `npm_publish`…).
    pub action: String,
    /// Sobre qué (un repositorio, una carpeta…). Vacío: cualquiera.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
}

/// Petición de «permitir para esta sesión» al responder ([`crate::Request::AnswerQuestion`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantRequest {
    /// Segundos que dura. Sin él, hasta que se reinicie el daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_s: Option<u64>,
    /// «Siempre» (#69): en vez de una concesión en memoria, una regla `allow` persistente en
    /// la configuración del bot, que queda como versión (`approval`). Solo en peticiones de
    /// permiso del motor (`tool:…`) que se pueden expresar como regla exacta.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always: bool,
    /// Con `always`, crear la regla sugerida de la pregunta (`explain.suggested_rule`, #345)
    /// en vez de la exacta. Tiene que ser exactamente la sugerida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
}

/// Alcance que el daemon ofrece para una pregunta pendiente de un turno verificado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskGrantOffer {
    pub task_id: crate::TaskId,
    pub approval: Approval,
    /// Vencimiento previsto si se acepta ahora. El definitivo está en la concesión.
    pub expires_at_ms: i64,
}

/// Concesión de sesión o tarea: las siguientes aprobaciones del mismo bot con la
/// misma acción y alcance se dan por respondidas con `answer` sin preguntar. Solo vive en
/// memoria: un reinicio del daemon las borra todas.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub id: GrantId,
    pub bot_id: BotId,
    /// Presente únicamente para una concesión ligada a una tarea.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<crate::TaskId>,
    pub approval: Approval,
    /// La respuesta que se da por buena.
    pub answer: String,
    /// Pregunta de la que salió.
    pub question_id: QuestionId,
    pub question: String,
    pub created_at_ms: i64,
    /// Cuándo deja de valer. `None`: hasta que se reinicie el daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    /// Aprobaciones que ha cubierto.
    #[serde(default)]
    pub uses: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names() {
        for u in [Urgency::Low, Urgency::Normal, Urgency::High] {
            assert_eq!(
                serde_json::to_string(&u).unwrap(),
                format!("\"{}\"", u.as_str())
            );
            assert_eq!(Urgency::parse(u.as_str()), Some(u));
        }
        for s in [
            QuestionState::Pending,
            QuestionState::Answered,
            QuestionState::Expired,
        ] {
            assert_eq!(
                serde_json::to_string(&s).unwrap(),
                format!("\"{}\"", s.as_str())
            );
            assert_eq!(QuestionState::parse(s.as_str()), Some(s));
        }
        let q: Question = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","bot_id":"00000000-0000-0000-0000-000000000000","question":"¿Sí?","state":"pending","created_at_ms":1}"#,
        )
        .unwrap();
        assert_eq!(q.urgency, Urgency::Normal);
        assert!(q.options.is_empty() && q.answer.is_none());
        assert!(q.expires_at_ms.is_none() && q.approval.is_none() && !q.grantable);
        assert_eq!(q.audience, QuestionAudience::Human);
        for a in [QuestionAudience::Human, QuestionAudience::Coordinator] {
            assert_eq!(QuestionAudience::parse(a.as_str()), Some(a));
        }
        let line = serde_json::to_string(&q).unwrap();
        assert!(
            !line.contains("grantable")
                && !line.contains("approval")
                && !line.contains("audience")
                && !line.contains("form"),
            "{line}"
        );
        assert!(q.form.is_none());
    }

    fn field(id: &str, kind: FormFieldKind, options: &[&str], default: &[&str]) -> FormField {
        FormField {
            id: id.into(),
            label: format!("Campo {id}"),
            kind,
            options: options.iter().map(|s| s.to_string()).collect(),
            default: default.iter().map(|s| s.to_string()).collect(),
            optional: false,
            other: false,
        }
    }

    fn trip() -> QuestionForm {
        let mut extras = field("extras", FormFieldKind::Multi, &["hotel", "coche"], &[]);
        extras.optional = true;
        QuestionForm {
            skippable: false,
            prompt: "Datos del viaje".into(),
            fields: vec![
                field("destino", FormFieldKind::Text, &[], &["Lugo"]),
                field("dias", FormFieldKind::Choice, &["1", "2", "3"], &["2"]),
                extras,
            ],
            steps: false,
            values: None,
        }
    }

    #[test]
    fn form_with_defaults_is_answered_in_one_step() {
        let form = trip();
        form.validate().unwrap();
        // Sin tocar nada: los valores por defecto.
        let all = form.fill(&FormValues::new()).unwrap();
        assert_eq!(all["destino"], ["Lugo"]);
        assert_eq!(all["dias"], ["2"]);
        assert!(all["extras"].is_empty());
        assert_eq!(
            form.answer_text(&all),
            "Campo destino: Lugo\nCampo dias: 2\nCampo extras: (nada)"
        );
        // Solo lo que cambia.
        let some = form
            .fill(&FormValues::from([(
                "extras".into(),
                vec!["coche".into(), "hotel".into()],
            )]))
            .unwrap();
        assert_eq!(some["extras"], ["coche", "hotel"]);
        assert_eq!(some["destino"], ["Lugo"]);
        for (bad, why) in [
            (
                FormValues::from([("nope".into(), vec!["x".into()])]),
                "ningún campo",
            ),
            (
                FormValues::from([("dias".into(), vec!["9".into()])]),
                "opciones",
            ),
            (
                FormValues::from([("dias".into(), vec!["1".into(), "2".into()])]),
                "un solo",
            ),
            (
                FormValues::from([("destino".into(), vec![" ".into()])]),
                "falta",
            ),
            (
                FormValues::from([("extras".into(), vec!["coche".into(), "coche".into()])]),
                "repetidos",
            ),
        ] {
            let e = form.fill(&bad).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        // Los clientes antiguos lo ven como texto, con opciones y valores por defecto.
        let text = form.fallback_text();
        assert!(
            text.contains("1. Campo destino (texto) [por defecto: Lugo]"),
            "{text}"
        );
        assert!(
            text.contains("2. Campo dias (una de: 1 · 2 · 3) [por defecto: 2]"),
            "{text}"
        );
        assert!(
            text.contains("3. Campo extras (varias de: hotel · coche) [opcional]"),
            "{text}"
        );
    }

    #[test]
    fn bad_forms_are_rejected() {
        let mut f = trip();
        f.fields[1].default = vec!["7".into()];
        assert!(f.validate().unwrap_err().contains("por defecto"));
        let mut f = trip();
        f.fields[0].id = "Destino".into();
        assert!(f.validate().unwrap_err().contains("inválido"));
        let mut f = trip();
        f.fields[1].id = "destino".into();
        assert!(f.validate().unwrap_err().contains("repetido"));
        let mut f = trip();
        f.fields[1].options = vec!["solo".into()];
        assert!(f.validate().unwrap_err().contains("2 opciones"));
        let mut f = trip();
        f.fields[0].options = vec!["a".into(), "b".into()];
        assert!(f.validate().unwrap_err().contains("texto"));
        let mut f = trip();
        f.fields.clear();
        assert!(f.validate().is_err());
        // Con `other`, una respuesta propia vale.
        let mut f = trip();
        f.fields[1].other = true;
        let v = f
            .fill(&FormValues::from([("dias".into(), vec!["10".into()])]))
            .unwrap();
        assert_eq!(v["dias"], ["10"]);
        // Ida y vuelta por JSON.
        let json = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<QuestionForm>(&json).unwrap(), f);
    }
}
