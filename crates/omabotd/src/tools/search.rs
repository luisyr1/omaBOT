//! `session_search`: el bot busca en conversaciones pasadas, en su memoria y en sus tareas y
//! rutinas (#129). Capacidad `memory`.
//!
//! FTS5 sin LLM: devuelve fragmentos literales (redactados) con las coincidencias entre «»,
//! de lo más relevante a lo menos. Con `around` lee los mensajes que rodean a un resultado.
//! Solo ve los canales de los que es miembro (y su directo), su propia memoria y sus tareas y
//! rutinas (todas, si coordina): lo impone el daemon, no el modelo.

use omabot_proto::{Author, Message, MessageId, SearchHit, SearchHitKind, SearchScope};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};
use crate::hub::search::{SearchArgs, Viewer};

/// Resultados por defecto y como mucho.
const DEFAULT_LIMIT: u32 = 8;
const MAX_LIMIT: u32 = 25;
/// Mensajes a cada lado con `around`, por defecto y como mucho.
const DEFAULT_WINDOW: usize = 5;
const MAX_WINDOW: usize = 20;
/// Caracteres de cada mensaje al leer alrededor.
const AROUND_CHARS: usize = 600;

pub fn tools() -> Vec<Tool> {
    vec![session_search()]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    around: Option<String>,
    #[serde(default)]
    window: Option<usize>,
}

fn session_search() -> Tool {
    Tool::new(
        "session_search",
        "Busca en conversaciones pasadas de tus canales, en tu memoria y en tus tareas y \
         rutinas, sin distinguir mayúsculas ni tildes. Úsala antes de decir que no lo sabes o \
         de pedir que te repitan algo que ya se habló («¿qué decidimos sobre…?»). Devuelve \
         fragmentos literales con las coincidencias entre «», del más relevante al menos, con \
         el id de cada mensaje; con `around` (ese id) lees los mensajes de alrededor.",
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Palabras a buscar (tienen que aparecer todas; la última \
                                    vale como principio de palabra). \"Entre comillas\": frase \
                                    exacta. -palabra: que no aparezca."
                },
                "scope": {
                    "type": "string",
                    "enum": ["all", "messages", "memory", "tasks", "routines"],
                    "description": "Dónde buscar (por defecto, all)."
                },
                "channel": {
                    "type": "string",
                    "description": "Solo en este canal (nombre o id): solo mensajes."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_LIMIT,
                    "description": format!("Cuántos resultados (por defecto {DEFAULT_LIMIT}).")
                },
                "around": {
                    "type": "string",
                    "description": "Id de un mensaje (de un resultado): lee los mensajes de \
                                    antes y después en vez de buscar."
                },
                "window": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_WINDOW,
                    "description": format!(
                        "Con around: mensajes a cada lado (por defecto {DEFAULT_WINDOW})."
                    )
                }
            },
            "additionalProperties": false
        }),
        run,
    )
}

async fn run(ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
    let args: Args = parse_args(args)?;
    if let Some(around) = args.around.as_deref() {
        let id: MessageId = around
            .trim()
            .parse()
            .map_err(|_| format!("«{around}» no es un id de mensaje"))?;
        return read_around(&ctx, id, args.window.unwrap_or(DEFAULT_WINDOW));
    }
    let query = args
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .ok_or("falta `query` (o `around` para leer alrededor de un mensaje)")?;
    let scope = match args.scope.as_deref() {
        None => SearchScope::All,
        Some(s) => SearchScope::parse(s).ok_or_else(|| {
            format!("scope desconocido: {s} (all, messages, memory, tasks, routines)")
        })?,
    };
    let limit = args.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let (hits, took_ms) = ctx
        .hub
        .search(
            SearchArgs {
                query,
                scope,
                limit: Some(limit),
                channel: args.channel.as_deref(),
            },
            Viewer::Bot(&ctx.bot),
        )
        .map_err(|(_, m)| m)?;
    if hits.is_empty() {
        return Ok(ToolOutput::text(format!(
            "Nada sobre «{query}» en lo que puedes ver. Prueba con otras palabras o con menos."
        ))
        .with_data(json!({ "hits": hits, "took_ms": took_ms })));
    }
    let mut text = format!(
        "{} {} para «{query}»:\n",
        hits.len(),
        if hits.len() == 1 {
            "resultado"
        } else {
            "resultados"
        }
    );
    for (i, h) in hits.iter().enumerate() {
        text.push_str(&format!("\n{}. {}", i + 1, describe(&ctx, h)));
    }
    if hits.iter().any(|h| h.kind == SearchHitKind::Message) {
        text.push_str("\n\nPara leer la conversación alrededor de un mensaje: around con su id.");
    }
    Ok(ToolOutput::text(ctx.hub.redact(&text))
        .with_data(json!({ "hits": hits, "took_ms": took_ms })))
}

/// Una línea por resultado: dónde, quién, cuándo, el fragmento y el id.
fn describe(ctx: &ToolCtx, h: &SearchHit) -> String {
    let snippet = h.snippet_text("«", "»");
    let when = crate::memory::date_time(h.created_at_ms);
    match h.kind {
        SearchHitKind::Message => {
            let channel = h
                .channel_id
                .and_then(|c| {
                    ctx.hub
                        .db(|s| s.find_channel(&c.to_string()))
                        .ok()
                        .flatten()
                })
                .map(|c| match c.bot_id {
                    Some(b) => format!("directo con {}", ctx.hub.bot_name(b)),
                    None => format!("#{}", c.name),
                })
                .unwrap_or_else(|| "canal".into());
            let who = author_name(ctx, h.author.as_ref());
            let id = h.message_id.map(|m| m.to_string()).unwrap_or_default();
            format!("[{channel} · {who} · {when}] {snippet} (mensaje {id})")
        }
        SearchHitKind::Memory => {
            let id = h.memory_entry_id.clone().unwrap_or_default();
            format!(
                "[tu memoria · {}] {snippet} (entrada {id})",
                &when[..when.len().min(10)]
            )
        }
        SearchHitKind::Task => {
            let id = h.task_id.map(|t| t.to_string()).unwrap_or_default();
            let title = h.title.clone().unwrap_or_default();
            if snippet == title {
                format!("[tarea · {when}] {snippet} (tarea {id})")
            } else {
                format!("[tarea «{title}» · {when}] {snippet} (tarea {id})")
            }
        }
        SearchHitKind::Routine => {
            let id = h.routine_id.map(|r| r.to_string()).unwrap_or_default();
            let title = h.title.clone().unwrap_or_default();
            format!("[rutina «{title}»] {snippet} (rutina {id})")
        }
        // Un bot no busca en la biblioteca (lee las suyas con skill_read); por si acaso.
        SearchHitKind::Skill => {
            let name = h.skill_name.clone().unwrap_or_default();
            format!("[skill «{name}»] {snippet}")
        }
    }
}

fn author_name(ctx: &ToolCtx, author: Option<&Author>) -> String {
    match author {
        Some(Author::Bot { bot_id }) if *bot_id == ctx.bot.id => "tú".into(),
        Some(Author::Bot { bot_id }) => ctx.hub.bot_name(*bot_id),
        Some(Author::System) => "aviso".into(),
        _ => "persona".into(),
    }
}

fn read_around(ctx: &ToolCtx, id: MessageId, window: usize) -> Result<ToolOutput, String> {
    let window = window.clamp(1, MAX_WINDOW);
    let (channel, messages) = ctx
        .hub
        .messages_around_for_bot(&ctx.bot, id, window)
        .map_err(|(_, m)| m)?;
    let mut text = format!("Mensajes alrededor de {id}:\n");
    for m in &messages {
        text.push_str(&format!("\n{}", line(ctx, m, m.id == id)));
    }
    Ok(ToolOutput::text(ctx.hub.redact(&text)).with_data(json!({
        "channel_id": channel,
        "message_ids": messages.iter().map(|m| m.id).collect::<Vec<_>>(),
    })))
}

fn line(ctx: &ToolCtx, m: &Message, target: bool) -> String {
    let (body, cut) = crate::redact::clip(m.text.trim(), AROUND_CHARS);
    let mark = if target { "→ " } else { "" };
    format!(
        "{mark}[{} · {}] {body}{}",
        author_name(ctx, Some(&m.author)),
        crate::memory::date_time(m.created_at_ms),
        if cut { "…" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use crate::hub::Hub;
    use crate::tools::{err_result, ok_result};
    use omabot_proto::{CAP_COORDINATION, CAP_MEMORY, MemoryOrigin};
    use serde_json::json;

    #[tokio::test]
    async fn finds_own_channels_and_memory_but_not_others() {
        let hub = Hub::for_tests();
        let lumi = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let otro = hub.test_bot("Otro", &[CAP_MEMORY]);
        let lumi_dm = lumi.channel_id.expect("canal directo");
        let otro_dm = otro.channel_id.expect("canal directo");
        let said = hub.test_message(lumi_dm, "Decidimos que la caché vaya en SQLite.");
        hub.test_message(otro_dm, "Decidimos que la caché vaya en Redis.");
        hub.add_memory(
            lumi.id,
            "La persona prefiere caché local",
            MemoryOrigin::Person,
        )
        .unwrap();
        hub.add_memory(otro.id, "Caché compartida en Otro", MemoryOrigin::Person)
            .unwrap();
        let call = |args| {
            let (hub, bot) = (hub.clone(), lumi.clone());
            async move { hub.tools.call_as(&hub, &bot, "session_search", args).await }
        };

        let (text, data) = ok_result(call(json!({"query": "CACHE"})).await);
        assert!(text.contains("«caché»"), "{text}");
        assert!(text.contains("SQLite") && !text.contains("Redis"), "{text}");
        assert!(
            text.contains("tu memoria") && !text.contains("Otro"),
            "{text}"
        );
        assert!(text.contains(&said.to_string()), "{text}");
        assert_eq!(data["hits"].as_array().unwrap().len(), 2);

        // Solo la memoria.
        let (text, _) = ok_result(call(json!({"query": "cache", "scope": "memory"})).await);
        assert!(
            text.contains("1 resultado") && text.contains("local"),
            "{text}"
        );

        // Un canal ajeno no se puede pedir.
        let e = err_result(call(json!({"query": "cache", "channel": otro_dm.to_string()})).await);
        assert!(e.contains("no eres miembro"), "{e}");

        // Alrededor de su mensaje, sí; del de otro, como si no existiera.
        let (text, _) = ok_result(call(json!({"around": said.to_string()})).await);
        assert!(text.contains("→ [persona"), "{text}");
        let other_msg = hub.test_message(otro_dm, "otro mensaje");
        let e = err_result(call(json!({"around": other_msg.to_string()})).await);
        assert!(e.contains("no hay ningún mensaje"), "{e}");

        let (text, _) = ok_result(call(json!({"query": "inexistentezzz"})).await);
        assert!(text.starts_with("Nada sobre"), "{text}");
        let e = err_result(call(json!({})).await);
        assert!(e.contains("falta `query`"), "{e}");
        let e = err_result(call(json!({"query": "x", "scope": "todo-mal"})).await);
        assert!(e.contains("scope desconocido"), "{e}");
    }

    #[tokio::test]
    async fn needs_the_memory_capability() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        assert!(coordi.capabilities.iter().any(|c| c == CAP_COORDINATION));
        let e = err_result(
            hub.tools
                .call_as(&hub, &coordi, "session_search", json!({"query": "x"}))
                .await,
        );
        assert!(e.contains("capacidad"), "{e}");
    }
}
