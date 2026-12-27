//! Lo justo de `openclaw.json` y del `config.yaml` de Hermes: dónde está cada agente y qué tenía
//! conectado. Solo se miran los nombres de los apartados. Los valores, que pueden ser claves, se
//! descartan al leerlos y no salen de aquí.

use std::collections::BTreeMap;

use serde::{Deserialize, de::IgnoredAny};

type Names = BTreeMap<String, IgnoredAny>;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct OpenClaw {
    agents: Agents,
    /// El único agente, antes de que pudiera haber varios.
    agent: Listed,
    channels: Names,
    mcp: Mcp,
    #[serde(rename = "mcpServers", alias = "mcp_servers")]
    servers: Names,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Mcp {
    servers: Names,
}

/// Solo interesa la posición en la lista, nunca la orden, el nombre ni el destino.
pub(super) fn job_count(text: &str) -> Option<usize> {
    #[derive(Deserialize)]
    struct Schedule {
        jobs: Vec<IgnoredAny>,
    }
    serde_json::from_str::<Schedule>(text)
        .map(|s| s.jobs.len())
        .or_else(|_| serde_json::from_str::<Vec<IgnoredAny>>(text).map(|jobs| jobs.len()))
        .ok()
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Agents {
    defaults: Listed,
    list: Vec<Listed>,
    entries: BTreeMap<String, Listed>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Listed {
    id: String,
    workspace: Option<String>,
}

pub(super) struct Declared {
    pub(super) id: String,
    pub(super) workspace: Option<String>,
}

impl OpenClaw {
    pub(super) fn connectors(&self) -> usize {
        self.mcp.servers.len() + self.servers.len()
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        // Casi siempre es JSON normal. El tolerante, solo si hace falta.
        serde_json::from_str(text)
            .or_else(|_| serde_json::from_str(&plain_json(text)))
            .ok()
    }

    pub(super) fn default_workspace(&self) -> Option<&str> {
        self.agents
            .defaults
            .workspace
            .as_deref()
            .or(self.agent.workspace.as_deref())
    }

    pub(super) fn agents(self) -> Vec<Declared> {
        let entries = self.agents.entries.into_iter().map(|(id, mut entry)| {
            entry.id = id;
            entry
        });
        entries
            .chain(self.agents.list)
            .map(|a| Declared {
                id: a.id,
                workspace: a.workspace,
            })
            .collect()
    }

    pub(super) fn channels(&self) -> Vec<&'static str> {
        known_channels(self.channels.keys().map(String::as_str))
    }
}

/// Nombres conocidos: lo que no está en la lista no se enseña.
pub(super) fn known_channels<'a>(names: impl Iterator<Item = &'a str>) -> Vec<&'static str> {
    const KNOWN: [(&str, &str); 11] = [
        ("telegram", "Telegram"),
        ("whatsapp", "WhatsApp"),
        ("discord", "Discord"),
        ("slack", "Slack"),
        ("signal", "Signal"),
        ("imessage", "iMessage"),
        ("matrix", "Matrix"),
        ("msteams", "Teams"),
        ("googlechat", "Google Chat"),
        ("mattermost", "Mattermost"),
        ("email", "correo"),
    ];
    let mut out = Vec::new();
    for name in names {
        if let Some((_, label)) = KNOWN.iter().find(|(id, _)| *id == name)
            && !out.contains(label)
        {
            out.push(*label);
        }
    }
    out
}

/// `openclaw.json` admite comentarios, comas de más, claves sin comillas y comillas simples.
/// Lo pasa a JSON normal; si no lo consigue, el lector de JSON lo rechazará.
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' | '\'' => {
                out.push('"');
                while let Some(d) = chars.next() {
                    match d {
                        '\\' => match chars.next() {
                            Some('\'') => out.push('\''),
                            Some('\n') | None => {}
                            Some(e) => out.extend(['\\', e]),
                        },
                        d if d == c => break,
                        '"' => out.push_str("\\\""),
                        d => out.push(d),
                    }
                }
                out.push('"');
            }
            '/' if chars.peek() == Some(&'/') => while chars.next_if(|d| *d != '\n').is_some() {},
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for d in chars.by_ref() {
                    if last == '*' && d == '/' {
                        break;
                    }
                    last = d;
                }
            }
            '}' | ']' => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
                out.push(c);
            }
            c if c.is_alphabetic() || c == '_' || c == '$' => {
                let mut word = String::from(c);
                while let Some(d) =
                    chars.next_if(|d| d.is_alphanumeric() || matches!(d, '_' | '$' | '-'))
                {
                    word.push(d);
                }
                if matches!(word.as_str(), "true" | "false" | "null") {
                    out.push_str(&word);
                } else {
                    out.extend(['"']);
                    out.push_str(&word);
                    out.push('"');
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Lo que se sabe de un `config.yaml` sin interpretarlo: los nombres de sus apartados y de lo que
/// cuelga de `mcp_servers`. Ni anclas, ni etiquetas, ni valores.
#[derive(Default)]
pub(super) struct Hermes {
    pub(super) channels: Vec<&'static str>,
    pub(super) connectors: usize,
}

pub(super) fn hermes(text: &str) -> Hermes {
    let mut sections: Vec<&str> = Vec::new();
    let mut connectors = 0;
    let mut inside = "";
    let mut indent = None;
    for line in text.lines() {
        let key = line.trim_start();
        let depth = line.len() - key.len();
        let Some((name, _)) = key.split_once(':') else {
            continue;
        };
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            continue;
        }
        if depth == 0 {
            inside = name;
            indent = None;
            sections.push(name);
            continue;
        }
        if *indent.get_or_insert(depth) != depth {
            continue;
        }
        match inside {
            "mcp_servers" => connectors += 1,
            "platforms" | "gateway" => sections.push(name),
            _ => {}
        }
    }
    Hermes {
        channels: known_channels(sections.into_iter()),
        connectors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_agents_from_relaxed_json_and_drops_values() {
        let config = OpenClaw::parse(
            r#"{
              // comentario con "comillas"
              agents: {
                defaults: { workspace: '~/.openclaw/workspace' },
                entries: { ventas: { workspace: "~/.openclaw/workspace-ventas", identity: { name: "Vera" } }, },
                list: [{ id: "casa", name: "Casa" },],
              },
              channels: { telegram: { botToken: "123:clave // no comentario" }, raro: {} },
              /* fin */
            }"#,
        )
        .unwrap();
        assert_eq!(config.channels(), ["Telegram"]);
        assert_eq!(config.default_workspace(), Some("~/.openclaw/workspace"));
        let agents = config.agents();
        assert_eq!(agents[0].id, "ventas");
        assert_eq!(agents[1].id, "casa");
    }

    #[test]
    fn hostile_json_is_refused_without_hanging() {
        for bad in [
            "",
            "{",
            "'",
            "/*",
            "\\",
            r#"{"agents": 5}"#,
            &"[".repeat(200_000),
            &format!(r#"{{"agents":{}"#, r#"{"list":["#.repeat(5000)),
        ] {
            assert!(OpenClaw::parse(bad).is_none());
        }
        assert!(OpenClaw::parse("{}").is_some());
    }

    #[test]
    fn yaml_is_only_skimmed_for_names() {
        let config = hermes(
            "model:\n  api_key: sk-clave\ntelegram:\n  token: x\nmcp_servers:\n  uno:\n    command: x\n    env:\n      A: b\n  dos: {}\nbomba: &a [*a, *a]\n<<: *a\n",
        );
        assert_eq!(config.channels, ["Telegram"]);
        assert_eq!(config.connectors, 2);
    }
}
