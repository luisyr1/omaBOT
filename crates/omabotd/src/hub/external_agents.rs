//! Conversión local por lista positiva. Los datos no reconocidos no pasan al borrador.

use omabot_proto::{
    CAP_SKILLS, CAP_WEB,
    sharing::{
        ExternalAgent, ExternalAgentFormat, MAX_SHARE_BYTES, SHARE_VERSION, ShareDocument,
        SharedBot, SharedSkill,
    },
};
use serde_json::Value;

use crate::skills::{parse_skill_md, scalar, split_frontmatter};

pub(super) fn convert(source: &ExternalAgent) -> Result<(ShareDocument, Vec<String>), String> {
    let size = source.content.len()
        + source.skill.as_ref().map_or(0, String::len)
        + source.name.as_ref().map_or(0, String::len);
    if size > MAX_SHARE_BYTES {
        return Err("los datos de origen superan 128 KiB en total".into());
    }
    let raw = source.content.trim_start_matches('\u{feff}');
    let mut warnings = Vec::new();
    let mut bot = SharedBot {
        name: "Agente importado".into(),
        template: None,
        engine: "default".into(),
        model: None,
        effort: None,
        mascot: None,
        soul: String::new(),
        instructions: String::new(),
        capabilities: Vec::new(),
        routines: Vec::new(),
        skills: Vec::new(),
    };
    match source.format {
        ExternalAgentFormat::ClaudeCode => claude(raw, &mut bot, &mut warnings)?,
        ExternalAgentFormat::OpenAiAssistant => assistant(raw, &mut bot, &mut warnings)?,
        ExternalAgentFormat::AgentsMd => bot.instructions = raw.to_owned(),
        ExternalAgentFormat::SoulMd => bot.soul = raw.to_owned(),
    }
    if bot.soul.trim().is_empty() && bot.instructions.trim().is_empty() {
        return Err("el fichero no contiene instrucciones ni texto de personalidad".into());
    }
    if let Some(name) = &source.name {
        bot.name = name.to_owned();
    }

    let mut skills = Vec::new();
    if let Some(text) = &source.skill {
        let skill = parse_skill_md(text)?;
        skills.push(SharedSkill {
            name: skill.name.ok_or("falta el nombre en SKILL.md")?,
            description: skill
                .description
                .ok_or("falta la descripción en SKILL.md")?,
            body: skill.body,
        });
        warnings.push("De SKILL.md solo se trasladan el nombre, la descripción y el texto. No se asigna ni se copian metadatos o ficheros auxiliares.".into());
    }

    warnings.push("Solo se lee lo aportado. No se trasladan memorias, historial, credenciales, rutinas ni conexiones, ni se siguen referencias a otros ficheros.".into());
    Ok((
        ShareDocument {
            version: SHARE_VERSION,
            team: None,
            bots: vec![bot],
            skills,
        },
        warnings,
    ))
}

fn claude(raw: &str, bot: &mut SharedBot, warnings: &mut Vec<String>) -> Result<(), String> {
    let (front, body) = split_frontmatter(raw, "el agente de Claude Code")?;
    let mut tools = None;
    let mut has_denials = false;
    let mut omitted_fields = false;
    let mut name = None;
    let mut i = 0;
    while i < front.len() {
        let line = front[i];
        i += 1;
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((key, raw)) = line.split_once(':') else {
            return Err("se esperaba una clave de primer nivel en el frontmatter".into());
        };
        // Conserva juntos los bloques de descripción, las secuencias y los mapas a omitir.
        let start = i;
        while i < front.len()
            && (front[i].starts_with([' ', '\t', '-']) || front[i].trim().is_empty())
        {
            i += 1;
        }
        let cont = &front[start..i];
        let raw = raw.trim();
        match key.trim() {
            "name" if name.is_none() => {
                let value = scalar(raw, cont).filter(|s| !s.trim().is_empty());
                name = Some(value.ok_or("el nombre del agente debe ser texto")?);
            }
            "tools" if tools.is_none() => tools = Some(tool_names(raw, cont)),
            "name" | "tools" => return Err("campo repetido en el agente de Claude Code".into()),
            "disallowedTools" => has_denials = true,
            _ => omitted_fields = true,
        }
    }
    bot.name = name.ok_or("falta el nombre en el agente de Claude Code")?;
    bot.instructions = body;

    match tools {
        None => warnings.push("No se heredan herramientas de Claude Code.".into()),
        Some(_) if has_denials => warnings.push(
            "No se proponen capacidades porque la política disallowedTools no es portable.".into(),
        ),
        Some(items) => {
            let mut web = false;
            let mut skills = false;
            let mut unsupported = false;
            for tool in &items {
                match tool.trim().trim_matches(['\'', '"']) {
                    "WebSearch" | "WebFetch" => web = true,
                    "Skill" => skills = true,
                    _ => unsupported = true,
                }
            }
            if web {
                bot.capabilities.push(CAP_WEB.into());
                warnings.push(
                    "Propuesta: WebSearch o WebFetch → web. El alcance no es idéntico.".into(),
                );
            }
            if skills {
                bot.capabilities.push(CAP_SKILLS.into());
                warnings
                    .push("Propuesta: Skill → skills. No activa ni asigna ninguna skill.".into());
            }
            if unsupported {
                warnings.push("Hay herramientas de Claude Code sin equivalencia segura. No se copian ni se conceden permisos por ellas.".into());
            }
        }
    }
    if omitted_fields {
        warnings.push("Se omiten los demás campos de Claude Code, como descripción de despacho, modelo, hooks, MCP, permisos, memoria y referencias a skills.".into());
    }
    Ok(())
}

fn tool_names<'a>(raw: &'a str, cont: &'a [&str]) -> Vec<&'a str> {
    if raw.is_empty() {
        return cont
            .iter()
            .filter_map(|s| s.trim().strip_prefix("- "))
            .collect();
    }
    let raw = raw
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw);
    raw.split(',').collect()
}

fn assistant(raw: &str, bot: &mut SharedBot, warnings: &mut Vec<String>) -> Result<(), String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|_| "JSON inválido para un Assistant de OpenAI")?;
    let obj = value
        .as_object()
        .filter(|o| o.get("object").and_then(Value::as_str) == Some("assistant"))
        .ok_or("se esperaba un objeto Assistant de OpenAI (object: assistant)")?;
    let text = |key| match obj.get(key) {
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(Value::Null) | None => Ok(None),
        _ => Err("el nombre y las instrucciones del Assistant deben ser texto"),
    };
    if let Some(name) = text("name")?.filter(|s| !s.trim().is_empty()) {
        bot.name = name.into();
    }
    bot.instructions = text("instructions")?.unwrap_or_default().into();
    if let Some(tools) = obj.get("tools") {
        let tools = tools
            .as_array()
            .ok_or("tools debe ser una lista en el Assistant")?;
        if !tools.is_empty() {
            warnings.push("No se trasladan las herramientas del Assistant: File Search, Code Interpreter y las funciones no tienen una equivalencia de permisos directa.".into());
        }
    }
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "object" | "name" | "instructions" | "tools"))
    {
        warnings.push("Se omiten los demás campos del Assistant, como el modelo, la descripción, los metadatos y los recursos de herramientas.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ExternalAgentFormat::*;

    fn source(format: ExternalAgentFormat, content: &str) -> ExternalAgent {
        ExternalAgent {
            format,
            content: content.into(),
            name: None,
            skill: None,
        }
    }

    #[test]
    fn markdown_uses_explicit_name_and_never_resolves_references() {
        let text = "\u{feff}# Turnos\n\nConsulta [el anexo](anexo.md).";
        let mut input = source(AgentsMd, text);
        input.name = Some("Mapas".into());
        let (doc, _) = convert(&input).unwrap();
        assert_eq!(doc.bots[0].name, "Mapas");
        assert_eq!(
            doc.bots[0].instructions,
            text.trim_start_matches('\u{feff}')
        );
        assert!(doc.bots[0].soul.is_empty());
        input.format = SoulMd;
        let (doc, _) = convert(&input).unwrap();
        assert_eq!(doc.bots[0].soul, text.trim_start_matches('\u{feff}'));
        assert!(doc.bots[0].instructions.is_empty());
        assert!(doc.bots[0].capabilities.is_empty());
    }

    #[test]
    fn claude_suggests_only_listed_tools_and_does_not_inherit_denials() {
        let prefix =
            "---\r\nname: 'atlas'\r\ntools:\r\n  - WebFetch\r\n  - 'Skill'\r\n  - Edit\r\n";
        let body = "---\r\nOrdena el atlas.\r\n";
        let (doc, _) = convert(&source(ClaudeCode, &format!("{prefix}{body}"))).unwrap();
        assert_eq!(doc.bots[0].capabilities, ["web", "skills"]);
        let input = format!("{prefix}disallowedTools: WebFetch\r\n{body}");
        let (doc, warnings) = convert(&source(ClaudeCode, &input)).unwrap();
        assert!(doc.bots[0].capabilities.is_empty());
        assert!(warnings.iter().any(|w| w.contains("disallowedTools")));
        let (doc, _) = convert(&source(
            ClaudeCode,
            "---\nname: atlas\n---\nOrdena el atlas.",
        ))
        .unwrap();
        assert!(doc.bots[0].capabilities.is_empty());
    }

    #[test]
    fn malformed_and_oversize_inputs_are_rejected() {
        for (format, content) in [
            (ClaudeCode, "---\nname: sin-cierre\n"),
            (ClaudeCode, "---\nname: repetido\nname: otro\n---\nTexto"),
            (OpenAiAssistant, r#"{"name":"no-es-un-assistant"}"#),
            (
                OpenAiAssistant,
                r#"{"object":"assistant","instructions":1}"#,
            ),
            (AgentsMd, " \n "),
        ] {
            assert!(convert(&source(format, content)).is_err());
        }
        let mut input = source(AgentsMd, &"a".repeat(MAX_SHARE_BYTES));
        input.skill = Some("extra".into());
        assert!(convert(&input).unwrap_err().contains("128 KiB"));
    }
}
