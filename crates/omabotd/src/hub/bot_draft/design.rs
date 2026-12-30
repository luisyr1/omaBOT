//! Un bot diseñado hablando con otro (#1771): el modelo del chat lo propone con `design_propose`.
//!
//! Lo que llega es tan poco de fiar como en una propuesta por frase y pasa por las mismas listas:
//! los permisos que no existen se quitan y los demás solo se enumeran, para que la persona los
//! marque. No se puede elegir motor, activar habilidades ni dar la capacidad de proponer bots. Se
//! guarda en el chat, con lo que se había leído de fuera en esa conversación.

use omabot_proto::{
    BOT_DESIGN_TESTS, Bot, BotDesign, BotDesignTest, MAX_AGENTS_BYTES, MAX_SOUL_BYTES, now_ms,
};

use super::super::outflow::{Read, Source};
use super::*;

const MAX_TEST_CHARS: usize = 400;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DesignArgs {
    name: String,
    look: DesignLook,
    personality: String,
    instructions: String,
    #[serde(default)]
    permissions: Vec<BotDraftPermission>,
    tests: Vec<BotDesignTest>,
}

/// Lo que falte o no exista queda como de serie.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct DesignLook {
    shape: String,
    style: String,
    eyes: String,
    gaze: String,
    accessory: String,
    color: String,
}

/// Esquema de los argumentos de `design_propose`.
pub(crate) fn schema() -> serde_json::Value {
    let offered = PERMISSIONS
        .iter()
        .chain([&VAULT])
        .map(|(id, about)| format!("{id} ({about})"))
        .collect::<Vec<_>>()
        .join("; ");
    json!({
        "type": "object",
        "properties": {
            "name": {"type": "string", "description": format!("Nombre corto y único, hasta {MAX_NAME} caracteres. Ni personas reales ni marcas.")},
            "look": {
                "type": "object",
                "description": "Su mascota.",
                "properties": {
                    "shape": {"type": "string", "enum": MASCOT_KINDS},
                    "style": {"type": "string", "enum": MASCOT_MATERIALS},
                    "eyes": {"type": "string", "enum": MASCOT_EYES},
                    "gaze": {"type": "string", "enum": MASCOT_GAZES},
                    "accessory": {"type": "string", "enum": MASCOT_ACCESSORIES},
                    "color": {"type": "string", "enum": COLORS.map(|(id, _)| id)}
                },
                "required": ["shape", "color"],
                "additionalProperties": false
            },
            "personality": {"type": "string", "description": "Cómo es y cómo habla: dos o tres frases que le hablen de tú."},
            "instructions": {"type": "string", "description": "Qué hace, cómo lo entrega, qué pregunta antes y qué no hace. Una lista de frases cortas en Markdown."},
            "permissions": {
                "type": "array",
                "maxItems": MAX_PERMISSIONS,
                "description": format!("Solo los imprescindibles; vacía si le basta con hablar. No los concedes: la persona los marca. Ids: {offered}; plugin:<id> de un complemento instalado."),
                "items": {
                    "type": "object",
                    "properties": {
                        "capability": {"type": "string"},
                        "reason": {"type": "string", "description": "Para qué lo necesita, en una frase para la persona."}
                    },
                    "required": ["capability", "reason"],
                    "additionalProperties": false
                }
            },
            "tests": {
                "type": "array",
                "minItems": BOT_DESIGN_TESTS,
                "maxItems": BOT_DESIGN_TESTS,
                "description": "Tres pruebas para cuando exista: un caso normal, uno al que le falta algo y uno que no le toca.",
                "items": {
                    "type": "object",
                    "properties": {
                        "ask": {"type": "string", "description": "Lo que le escribirá la persona."},
                        "expect": {"type": "string", "description": "Lo que debería hacer."}
                    },
                    "required": ["ask", "expect"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["name", "look", "personality", "instructions", "tests"],
        "additionalProperties": false
    })
}

/// Markdown sin caracteres ocultos. Conserva las líneas y su sangría.
fn visible_text(text: &str) -> String {
    text.lines()
        .map(|line| {
            let indent = line.chars().take_while(|c| *c == ' ').count().min(8);
            format!("{}{}", " ".repeat(indent), visible(line))
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

impl Hub {
    /// Valida y guarda la propuesta de `author`. Devuelve también los permisos que hay, si alguno
    /// de los que pedía no existe.
    pub(crate) fn propose_design(
        &self,
        author: &Bot,
        args: DesignArgs,
    ) -> Result<(BotDesign, String), Failure> {
        // Ni recortada ni tachada: el modelo la corrige y la vuelve a mandar.
        for text in [&args.name, &args.personality, &args.instructions]
            .into_iter()
            .chain(args.permissions.iter().map(|p| &p.reason))
            .chain(args.tests.iter().flat_map(|t| [&t.ask, &t.expect]))
        {
            self.check_bot_publication(text)?;
        }
        let (bots, plugins) = self.dbx(|s| Ok((s.list_bots()?, s.list_plugins()?)))?;
        let taken: Vec<String> = bots.iter().map(|b| b.name.to_lowercase()).collect();
        let name = visible(&args.name);
        if !usable_name(&name, &taken) {
            return Err(bad(format!(
                "el nombre no vale: elige uno que no tenga nadie del equipo, con letras y {MAX_NAME} \
                 caracteres como mucho"
            )));
        }
        let long = |what: &str, text: &str, max: usize| {
            let text = visible_text(text);
            if text.is_empty() {
                Err(bad(format!("{what}: no puede ir vacío")))
            } else if text.len() > max {
                Err(bad(format!("{what}: no puede pasar de {} KiB", max / 1024)))
            } else {
                Ok(text)
            }
        };
        let soul = long("personality", &args.personality, MAX_SOUL_BYTES)?;
        let instructions = long("instructions", &args.instructions, MAX_AGENTS_BYTES)?;
        let tests: Vec<BotDesignTest> = args
            .tests
            .iter()
            .map(|t| BotDesignTest {
                ask: clip(&visible(&t.ask), MAX_TEST_CHARS),
                expect: clip(&visible(&t.expect), MAX_TEST_CHARS),
            })
            .filter(|t| !t.ask.is_empty() && !t.expect.is_empty())
            .collect();
        if tests.len() != BOT_DESIGN_TESTS {
            return Err(bad(format!(
                "tests: hacen falta {BOT_DESIGN_TESTS} pruebas, con lo que se pide y lo que debería hacer"
            )));
        }
        let offered = self.offered_permissions(plugins);
        let (permissions, discarded) = needed(
            args.permissions
                .into_iter()
                .map(|p| (p.capability, clip(&visible(&p.reason), MAX_REASON_CHARS))),
            &offered,
        );
        let look = args.look;
        let info = self.turn_info(author.id);
        let Some(channel_id) = info.channel.or(author.channel_id) else {
            return Err(bad(
                "esta conversación no tiene chat donde dejar la propuesta",
            ));
        };
        let design = BotDesign {
            id: omabot_store::new_id(),
            bot_id: author.id,
            channel_id,
            message_id: self.current_turn(author.id),
            draft: BotDraft {
                name,
                mascot: mascot(&Look {
                    forma: look.shape,
                    estilo: look.style,
                    ojos: look.eyes,
                    mirada: look.gaze,
                    accesorio: look.accessory,
                    color: look.color,
                }),
                soul,
                instructions,
                engine: ENGINE_DEFAULT.to_owned(),
                skills: Vec::new(),
                permissions,
            },
            tests,
            discarded,
            outside: self
                .conversation_read(channel_id, (info.read, info.tainted.is_some()))
                .outside_kinds()
                .map(str::to_owned)
                .collect(),
            created_at_ms: now_ms(),
            created_bot_id: None,
        };
        self.dbx(|s| s.save_bot_design(&design))?;
        tracing::info!(author = %author.id, design = %design.id, "bot propuesto");
        let ids = if discarded > 0 {
            offered
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            String::new()
        };
        Ok((design, ids))
    }

    /// Lo que ha leído el turno en curso y lo que se leyó para escribir lo anterior del chat: la
    /// propuesta puede salir de cualquiera. Una marca sin origen, o no poder mirarlo, cuenta como
    /// contenido de un tercero.
    fn conversation_read(&self, channel: Uuid, now: (Read, bool)) -> Read {
        let earlier = self
            .db(|s| s.channel_readings(channel))
            .unwrap_or_else(|e| {
                tracing::warn!("no se pudo mirar qué se había leído en el chat: {e}");
                vec![(0, Some(String::new()))]
            });
        earlier
            .into_iter()
            .map(|(bits, why)| (Read::from_bits(bits, why.is_some()), why.is_some()))
            .chain([now])
            .fold(Read::NONE, |all, (read, marked)| {
                let unknown = marked && !read.outside();
                all.union(read).union(if unknown {
                    Read::of(Source::Third)
                } else {
                    Read::NONE
                })
            })
    }
}

#[cfg(test)]
mod tests;
