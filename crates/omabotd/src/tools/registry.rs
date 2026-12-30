//! Registro de herramientas.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use omabot_proto::{Bot, ToolSpec};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::hub::Hub;

/// Lo que sabe una herramienta de quién la llama y con qué puede actuar.
#[derive(Clone)]
pub struct ToolCtx {
    /// El bot del token, recién leído del store.
    pub bot: Bot,
    /// Estado del daemon (store, turnos, eventos…), para las herramientas que lo tocan.
    pub hub: Arc<Hub>,
    /// Turno de la credencial emitida por el daemon, no de los argumentos.
    pub(crate) authenticated_turn: Option<omabot_proto::MessageId>,
    pub(crate) round: bool,
}

/// Resultado correcto de una herramienta.
#[derive(Clone, PartialEq)]
pub struct ToolOutput {
    /// Texto para el modelo.
    pub text: String,
    /// Datos estructurados opcionales (objeto JSON).
    pub data: Option<Value>,
}

impl std::fmt::Debug for ToolOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolOutput").finish_non_exhaustive()
    }
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

/// Fallo de la herramienta que el modelo debe ver (argumentos inválidos, recurso ausente…).
pub type ToolError = String;

/// Deserializa los argumentos de una herramienta; el error se le muestra al modelo.
pub fn parse_args<T: DeserializeOwned>(args: Value) -> Result<T, ToolError> {
    serde_json::from_value(args).map_err(|e| format!("argumentos inválidos: {e}"))
}

pub type ToolFuture = Pin<Box<dyn Future<Output = Result<ToolOutput, ToolError>> + Send>>;
pub type Handler = Arc<dyn Fn(ToolCtx, Value) -> ToolFuture + Send + Sync>;

/// Una herramienta: nombre, descripción, esquema JSON de entrada y manejador.
#[derive(Clone)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    /// Esquema JSON de los argumentos (`{"type": "object", …}`). El registro garantiza que
    /// llegan como objeto; el resto lo valida el manejador al deserializarlos.
    pub input_schema: Value,
    pub handler: Handler,
}

impl Tool {
    pub fn new<F, Fut>(
        name: &'static str,
        description: &'static str,
        input_schema: Value,
        handler: F,
    ) -> Self
    where
        F: Fn(ToolCtx, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        Self {
            name,
            description,
            input_schema,
            handler: Arc::new(move |ctx, args| Box::pin(handler(ctx, args))),
        }
    }

    pub fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name.to_owned(),
            description: self.description.to_owned(),
            input_schema: self.input_schema.clone(),
        }
    }
}

/// Herramientas por nombre, en orden alfabético.
#[derive(Default)]
pub struct Registry {
    tools: BTreeMap<&'static str, Tool>,
}

impl Registry {
    /// Registra una herramienta. Un nombre repetido es un error de programación.
    pub fn register(&mut self, tool: Tool) {
        assert!(
            valid_name(tool.name),
            "nombre de herramienta inválido: {}",
            tool.name
        );
        assert_eq!(
            tool.input_schema["type"], "object",
            "el esquema de {} debe ser de tipo object",
            tool.name
        );
        let name = tool.name;
        assert!(
            self.tools.insert(name, tool).is_none(),
            "herramienta repetida: {name}"
        );
    }

    pub fn get(&self, name: &str) -> Option<&Tool> {
        self.tools.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Tool> {
        self.tools.values()
    }
}

/// `snake_case` ASCII: lo que aceptan todos los motores en nombres de herramienta.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn noop(name: &'static str) -> Tool {
        Tool::new(name, "d", json!({"type": "object"}), |_, _| async {
            Ok(ToolOutput::text("ok"))
        })
    }

    #[test]
    fn register_and_list_sorted() {
        let mut r = Registry::default();
        r.register(noop("zeta"));
        r.register(noop("alfa"));
        let names: Vec<_> = r.iter().map(|t| t.name).collect();
        assert_eq!(names, ["alfa", "zeta"]);
        assert_eq!(r.get("alfa").unwrap().spec().input_schema["type"], "object");
        assert!(r.get("beta").is_none());
    }

    #[test]
    #[should_panic(expected = "repetida")]
    fn duplicate_panics() {
        let mut r = Registry::default();
        r.register(noop("x"));
        r.register(noop("x"));
    }

    #[test]
    fn names() {
        assert!(valid_name("bot_create"));
        assert!(!valid_name("Bot"));
        assert!(!valid_name("a-b"));
        assert!(!valid_name(""));
    }
}
