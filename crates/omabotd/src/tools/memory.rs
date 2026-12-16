//! `memory_add`, `memory_list`, `memory_edit` y `memory_forget`: el bot apunta, consulta,
//! corrige y olvida entradas de **su propia** memoria (`MEMORY.md`, #152). E
//! `instructions_propose` (#377): lo que la persona quiere «a partir de ahora» no va a la
//! memoria sino a sus instrucciones, como propuesta que ella acepta. Capacidad `memory`.
//!
//! No hay argumento de bot: siempre es el del token. Lo apuntado lleva la fecha de hoy y el
//! origen `bot`, pasa por la redacción de secretos y entra en el prompt de sus turnos
//! siguientes. La persona lo ve, lo edita y lo borra desde la app.
//!
//! `memory_add` admite `until` (caducidad, #374; una regla temporal, #377) y `merge` (fusionar:
//! quita esas entradas en la misma escritura, #376); no duplica lo que ya está y, si la memoria
//! está llena, el error dice cuánto falta y qué conviene fusionar o archivar. `memory_edit`
//! cambia un fragmento exacto de una entrada sin tocar el resto (#376). `memory_list` con
//! `journal` lee el diario de trabajo cerrado del bot (`memory/journal/AAAA-MM.md`, #375), para
//! consultarlo antes de preguntar o de afirmar qué se hizo.

use omabot_proto::{MAX_MEMORY_ENTRY_CHARS, MemoryOrigin};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};

pub fn tools() -> Vec<Tool> {
    vec![add(), list(), edit(), forget(), instructions_propose()]
}

fn add() -> Tool {
    Tool::new(
        "memory_add",
        "Apunta en tu memoria algo que te conviene recordar en conversaciones futuras (una \
         preferencia de la persona, un dato estable, un acuerdo). Una idea por entrada, corta \
         y en tus palabras; nunca contraseñas ni claves. Lo verás en tu prompt desde el \
         siguiente mensaje, y la persona puede verlo, editarlo y borrarlo. Si ya está, no se \
         duplica. Lo que la persona quiere «a partir de ahora» o «siempre» no va aquí: \
         propónlo con instructions_propose. Una regla con fin («esta semana», «hasta el \
         viernes») sí, con `until`. Si la memoria está llena, fusiona con `merge`.",
        json!({
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "description": format!(
                        "Lo que quieres recordar ({MAX_MEMORY_ENTRY_CHARS} caracteres como mucho)."
                    )
                },
                "until": {
                    "type": "string",
                    "description": "Si es temporal (un viaje, un plazo, una regla para esta \
                                    semana), el último día que vale, AAAA-MM-DD: al día \
                                    siguiente deja de entrar en tu prompt y omaBOT lo pasa al \
                                    archivo."
                },
                "merge": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Ids (de memory_list) de las entradas que esta resume o \
                                    sustituye: se quitan en la misma escritura. Úsalo para \
                                    fusionar entradas parecidas o hacer sitio."
                }
            },
            "required": ["text"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Args {
                text: String,
                #[serde(default)]
                until: Option<String>,
                #[serde(default)]
                merge: Vec<String>,
            }
            let Args { text, until, merge } = parse_args(args)?;
            let temporary = until.as_deref().is_some_and(|u| !u.trim().is_empty());
            if !temporary && crate::memory::looks_like_permanent_rule(&text) {
                return Err(
                    "eso suena a una instrucción permanente («a partir de ahora…»): no va a tu \
                     memoria. Propón el cambio en tus instrucciones con instructions_propose \
                     (la persona lo acepta); si tiene fin, apúntalo con `until`."
                        .into(),
                );
            }
            let added = ctx
                .hub
                .add_memory_merging(
                    ctx.bot.id,
                    &text,
                    MemoryOrigin::Bot,
                    until.as_deref(),
                    &merge,
                )
                .map_err(|(_, m)| m)?;
            let entry = &added.entry;
            let total = added.memory.entries.len();
            let mut msg = if added.duplicate && added.merged.is_empty() {
                format!(
                    "Ya estaba en tu memoria ({}): {}. No la he duplicado.",
                    entry.id, entry.text
                )
            } else if added.duplicate {
                format!("Ya lo decía {}: {}.", entry.id, entry.text)
            } else {
                format!("Apuntado en tu memoria ({}): {}.", entry.id, entry.text)
            };
            if !added.merged.is_empty() {
                msg.push_str(&format!(
                    " Fusionadas y quitadas: {}.",
                    added
                        .merged
                        .iter()
                        .map(|e| e.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            msg.push_str(&format!(" Tienes {total} entradas."));
            Ok(ToolOutput::text(msg).with_data(json!({
                "entry": entry,
                "duplicate": added.duplicate,
                "merged": added.merged,
            })))
        },
    )
}

fn edit() -> Tool {
    Tool::new(
        "memory_edit",
        "Corrige un fragmento de una entrada de tu memoria sin reescribirla entera: `old` es el \
         texto exacto que cambias (tiene que salir una sola vez en la entrada) y `new`, el que \
         lo sustituye (vacío para quitarlo). El resto de la entrada, su fecha y su origen se \
         conservan. Lo que protege omaBOT (de la persona, fijado o una decisión suya) no se \
         cambia.",
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "Id de la entrada (de memory_list)."},
                "old": {"type": "string", "description": "Fragmento exacto que cambiar."},
                "new": {"type": "string", "description": "Texto nuevo para ese fragmento."}
            },
            "required": ["id", "old", "new"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Args {
                id: String,
                old: String,
                new: String,
            }
            let Args { id, old, new } = parse_args(args)?;
            let (entry, _) = ctx
                .hub
                .patch_memory(ctx.bot.id, &id, &old, &new)
                .map_err(|(_, m)| m)?;
            Ok(ToolOutput::text(format!(
                "Corregido. La entrada ahora es {}: {}",
                entry.id, entry.text
            ))
            .with_data(json!({ "entry": entry })))
        },
    )
}

fn instructions_propose() -> Tool {
    Tool::new(
        "instructions_propose",
        "Cuando la persona te pide algo para siempre («a partir de ahora…», «siempre…», \
         «nunca…»), no lo apuntes en tu memoria: propón añadirlo a tus instrucciones \
         (AGENTS.md) como una regla. Queda como propuesta, con su diff, hasta que la persona la \
         acepte; entonces se aplica en todos tus turnos. Lo que tiene fin («esta semana») va a \
         memory_add con `until`.",
        json!({
            "type": "object",
            "properties": {
                "rule": {
                    "type": "string",
                    "description": "La regla, en una línea e imperativo («Responde en inglés en este canal»)."
                },
                "reason": {
                    "type": "string",
                    "description": "Por qué: lo que dijo la persona (500 caracteres como mucho)."
                }
            },
            "required": ["rule", "reason"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Args {
                rule: String,
                reason: String,
            }
            let Args { rule, reason } = parse_args(args)?;
            let proposal = ctx
                .hub
                .propose_own_rule(&ctx.bot, &rule, &reason)
                .map_err(|(_, m)| m)?;
            Ok(ToolOutput::text(format!(
                "Propuesta {} pendiente: añadir la regla a tus instrucciones. La persona verá el \
                 diff y decidirá; hasta que la acepte no cambia nada, así que no digas que ya \
                 está.",
                proposal.id
            ))
            .with_data(json!({ "proposal": proposal })))
        },
    )
}

fn list() -> Tool {
    Tool::new(
        "memory_list",
        "Lista las entradas de tu memoria con su id, fecha y origen (tú o la persona), de la \
         más antigua a la más reciente. Con `query`, busca por relevancia en tus entradas, \
         sin distinguir mayúsculas ni acentos. Úsala \
         antes de memory_forget para saber el id. Con `journal: true` lee en cambio tu diario de \
         trabajo cerrado (tareas fusionadas y rutinas terminadas, lo escribe omaBOT): consúltalo \
         antes de afirmar qué se hizo o de preguntar algo que ya consta.",
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Palabras o prefijos de la memoria. Con journal, texto contenido en la línea."
                },
                "journal": {
                    "type": "boolean",
                    "description": "Leer el diario (este mes y el anterior) en vez de la memoria."
                }
            },
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Args {
                #[serde(default)]
                query: Option<String>,
                #[serde(default)]
                journal: bool,
            }
            let Args { query, journal } = parse_args(args)?;
            if journal {
                let needle = query
                    .as_deref()
                    .map(str::trim)
                    .filter(|q| !q.is_empty())
                    .map(str::to_lowercase);
                let lines = ctx.hub.bot_journal(ctx.bot.id).map_err(|(_, m)| m)?;
                let found: Vec<&String> = lines
                    .iter()
                    .filter(|l| needle.as_ref().is_none_or(|n| l.to_lowercase().contains(n)))
                    .collect();
                let mut text = if lines.is_empty() {
                    "Tu diario está vacío este mes y el anterior.".to_owned()
                } else if found.is_empty() {
                    format!(
                        "Ninguna de las {} líneas del diario contiene eso.",
                        lines.len()
                    )
                } else {
                    format!("{} de {} líneas del diario:\n", found.len(), lines.len())
                };
                for l in &found {
                    text.push('\n');
                    text.push_str(l);
                }
                return Ok(ToolOutput::text(text)
                    .with_data(json!({"journal": found, "total": lines.len()})));
            }
            let (mem, total) = ctx
                .hub
                .memory_for_tool(ctx.bot.id, query.as_deref())
                .map_err(|(_, m)| m)?;
            let entries = mem.entries;
            let mut text = if total == 0 {
                "Tu memoria está vacía.".to_owned()
            } else if entries.is_empty() {
                format!("Ninguna de tus {total} entradas contiene eso.")
            } else {
                format!("{} de {total} entradas:\n", entries.len())
            };
            let today = crate::memory::today();
            for e in &entries {
                let when = match (&e.date, e.origin) {
                    (Some(d), Some(o)) => {
                        let mut m = format!(" [{d} · {}", o.as_file_str());
                        if e.pinned {
                            m.push_str(" · fijada");
                        }
                        if let Some(u) = &e.until {
                            m.push_str(&format!(" · hasta {u}"));
                            if *u < today {
                                m.push_str(", caducada: ya no está en tu prompt");
                            }
                        }
                        m.push(']');
                        m
                    }
                    _ => String::new(),
                };
                text.push_str(&format!("\n- {}{when} {}", e.id, e.text));
            }
            if (mem.in_prompt as usize) < total {
                text.push_str(&format!(
                    "\n\nEn tu prompt solo entran las {} más recientes: olvida o resume las que \
                     ya no te sirvan.",
                    mem.in_prompt
                ));
            }
            Ok(ToolOutput::text(text).with_data(json!({
                "entries": entries,
                "total": total,
                "in_prompt": mem.in_prompt,
            })))
        },
    )
}

fn forget() -> Tool {
    Tool::new(
        "memory_forget",
        "Olvida una entrada de tu memoria por su id (el de memory_list). Úsala si algo ya no es \
         verdad o la persona te pide que lo olvides.",
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "Id de la entrada (de memory_list)."}
            },
            "required": ["id"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Args {
                id: String,
            }
            let Args { id } = parse_args(args)?;
            let (gone, mem) = ctx.hub.forget_memory(ctx.bot.id, &id).map_err(|(_, m)| m)?;
            Ok(ToolOutput::text(format!(
                "Olvidado: {}. Te quedan {} entradas.",
                gone.text,
                mem.entries.len()
            ))
            .with_data(json!({ "forgotten": gone })))
        },
    )
}

#[cfg(test)]
mod tests {
    use crate::hub::Hub;
    use crate::tools::{err_result, ok_result};
    use omabot_proto::{CAP_COORDINATION, CAP_MEMORY, Event, MAX_MEMORY_ENTRY_CHARS, MemoryOrigin};
    use serde_json::json;

    #[tokio::test]
    async fn add_list_and_forget_only_own_memory() {
        let hub = Hub::for_tests();
        let lumi = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let otro = hub.test_bot("Otro", &[CAP_MEMORY]);
        let mut events = hub.subscribe();
        let call = |bot: &omabot_proto::Bot, name: &'static str, args| {
            let (hub, bot) = (hub.clone(), bot.clone());
            async move { hub.tools.call_as(&hub, &bot, name, args).await }
        };

        let (text, data) = ok_result(
            call(
                &lumi,
                "memory_add",
                json!({"text": "Prefiere el té verde."}),
            )
            .await,
        );
        assert!(text.contains("Apuntado"), "{text}");
        let id = data["entry"]["id"].as_str().unwrap().to_owned();
        assert_eq!(data["entry"]["origin"], "bot");
        assert!(matches!(
            events.try_recv(),
            Ok(Event::MemoryChanged { bot_id }) if bot_id == lumi.id
        ));
        hub.add_memory(otro.id, "Secreto de Otro", MemoryOrigin::Person)
            .unwrap();

        // Solo ve la suya.
        let (text, data) = ok_result(call(&lumi, "memory_list", json!({})).await);
        assert!(text.contains(&id) && text.contains("té verde"), "{text}");
        assert!(!text.contains("Secreto"), "{text}");
        assert_eq!(data["total"], 1);
        let (text, _) = ok_result(call(&lumi, "memory_list", json!({"query": "CAFÉ"})).await);
        assert!(text.contains("Ninguna"), "{text}");

        // El id de una entrada de otro bot no le sirve.
        let otro_id = hub.bot_memory(otro.id).unwrap().entries[0].id.clone();
        let e = err_result(call(&lumi, "memory_forget", json!({"id": otro_id})).await);
        assert!(e.contains("no hay ninguna entrada"), "{e}");
        assert_eq!(hub.bot_memory(otro.id).unwrap().entries.len(), 1);

        // Argumentos raros: el bot no puede elegir de quién es la memoria.
        let e = err_result(
            call(
                &lumi,
                "memory_add",
                json!({"text": "x", "bot": otro.id.to_string()}),
            )
            .await,
        );
        assert!(e.contains("argumentos inválidos"), "{e}");

        let (text, _) = ok_result(call(&lumi, "memory_forget", json!({"id": id})).await);
        assert!(text.contains("té verde"), "{text}");
        assert!(hub.bot_memory(lumi.id).unwrap().entries.is_empty());

        // Caducidad (#374): se apunta con la marca y se lista.
        let until = "2999-01-31";
        let (_, data) = ok_result(
            call(
                &lumi,
                "memory_add",
                json!({"text": "De viaje.", "until": until}),
            )
            .await,
        );
        assert_eq!(data["entry"]["until"], until);
        let (text, _) = ok_result(call(&lumi, "memory_list", json!({})).await);
        assert!(text.contains("· hasta 2999-01-31]"), "{text}");
        let e = err_result(call(&lumi, "memory_add", json!({"text": "x", "until": "ayer"})).await);
        assert!(e.contains("inválida"), "{e}");

        // El diario (#375): vacío, y luego con lo que apunta omaBOT.
        let (text, _) = ok_result(call(&lumi, "memory_list", json!({"journal": true})).await);
        assert!(text.contains("vacío"), "{text}");
        let day = crate::memory::today();
        let mem_path = hub.bot_memory(lumi.id).unwrap().path;
        crate::brief::append_routine_journal(
            std::path::Path::new(&mem_path).parent().unwrap(),
            &day,
            &uuid::Uuid::nil(),
            &crate::brief::routine_journal_line(&day, "Triaje", "hecha", &uuid::Uuid::nil()),
        )
        .unwrap();
        let (text, data) = ok_result(
            call(
                &lumi,
                "memory_list",
                json!({"journal": true, "query": "triaje"}),
            )
            .await,
        );
        assert!(text.contains("rutina «Triaje» · hecha"), "{text}");
        assert_eq!(data["total"], 1);
    }

    #[tokio::test]
    async fn memory_list_ranks_only_own_entries_and_redacts_manual_text() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[CAP_MEMORY, CAP_COORDINATION]);
        let other = hub.test_bot("Otro", &[CAP_MEMORY]);
        let low = "Encontró una brújula mientras anotaba el itinerario de todo el viaje.";
        let high = "Brújula, brújula y brújula.";
        hub.add_memory(bot.id, low, MemoryOrigin::Bot).unwrap();
        hub.add_memory_until(bot.id, high, MemoryOrigin::Bot, Some("2999-01-31"))
            .unwrap();
        hub.add_memory(other.id, high, MemoryOrigin::Bot).unwrap();
        hub.add_memory(other.id, "Brújula exclusiva", MemoryOrigin::Bot)
            .unwrap();
        let search = |query| {
            hub.tools
                .call_as(&hub, &bot, "memory_list", json!({"query": query}))
        };
        let (_, data) = ok_result(search("BRUJULA").await);
        assert_eq!(data["total"], 2);
        assert_eq!(data["entries"].as_array().unwrap().len(), 2);
        assert_eq!(data["entries"][0]["text"], high);
        assert_eq!(data["entries"][0]["until"], "2999-01-31");
        assert_eq!(data["entries"][1]["text"], low);
        let (_, data) = ok_result(search("exclusiva").await);
        assert_eq!(data["entries"], json!([]));
        let (_, data) = ok_result(search(" ").await);
        assert_eq!(data["entries"][0]["text"], low);
        let (_, data) = ok_result(search("RÚJULA").await);
        assert_eq!(data["entries"].as_array().unwrap().len(), 2);

        // Simula un cambio manual en la memoria ficticia, no una escritura por la herramienta.
        let path = hub.bot_memory(bot.id).unwrap().path;
        let secret = concat!("gh", "p_abcdefghijklmnopqrstuvwxyz0123456789");
        std::fs::write(
            path,
            format!("- [2000-01-01 · bot · hasta 2000-01-02] Canción de prueba en src/lib.rs :: --release {secret}\n- Otra entrada con src lib rs y release\n"),
        )
        .unwrap();
        let (text, data) = ok_result(search("cancion").await);
        assert!(text.contains("[redactado]"));
        assert!(text.contains("caducada"));
        assert_eq!(data["in_prompt"], 1);
        assert!(!data.to_string().contains(secret));
        let (_, data) = ok_result(search(secret).await);
        assert_eq!(data["entries"], json!([]));
        let (_, data) = ok_result(search("BRUJULA").await);
        assert_eq!(data["entries"], json!([]));
        for query in ["::", "--release", "src/lib.rs"] {
            let (_, data) = ok_result(search(query).await);
            assert_eq!(data["entries"].as_array().unwrap().len(), 1);
            assert!(data["entries"][0]["text"].as_str().unwrap().contains(query));
        }
    }

    #[tokio::test]
    async fn memory_list_falls_back_when_fts_cannot_run_the_query() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let other = hub.test_bot("Otro", &[CAP_MEMORY]);
        hub.add_memory(bot.id, "Brújula anterior", MemoryOrigin::Bot)
            .unwrap();
        hub.add_memory(other.id, "Brújula ajena", MemoryOrigin::Bot)
            .unwrap();
        let path = hub.bot_memory(bot.id).unwrap().path;
        let secret = concat!("gh", "p_abcdefghijklmnopqrstuvwxyz0123456789");
        std::fs::write(
            path,
            format!("- [2000-01-01 · bot · hasta 2000-01-02] Brújula nueva {secret}\n- Brújula privada\n"),
        )
        .unwrap();

        // SQLite rechaza una cadena de NOT demasiado profunda. No hace falta
        // corromper la base para provocar un error en la consulta real.
        let query = format!("BRUJULA -priv{}", " -irrelevante".repeat(300));
        assert!(
            hub.db(|store| store.search_memory_entries(bot.id, &query, 10))
                .is_err()
        );
        for query in [&query, "BRUJULA -priv", "RUJULA -priv"] {
            let (text, data) = ok_result(
                hub.tools
                    .call_as(&hub, &bot, "memory_list", json!({"query": query}))
                    .await,
            );
            assert_eq!(data["total"], 2);
            assert_eq!(data["entries"].as_array().unwrap().len(), 1);
            assert_eq!(data["entries"][0]["text"], "Brújula nueva [redactado]");
            assert_eq!(data["entries"][0]["until"], "2000-01-02");
            assert!(text.contains("caducada"), "{text}");
            assert!(!data.to_string().contains(secret));
        }
    }

    #[tokio::test]
    #[ignore = "medición manual, sin umbral dependiente de la máquina"]
    async fn benchmark_memory_list_10000_indexed() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let other = uuid::Uuid::now_v7();
        let path = hub.bot_memory(bot.id).unwrap().path;
        let content: String = (0..100)
            .map(|n| {
                let word = if n % 10 == 0 { "brújula" } else { "mapa" };
                format!("- Nota {n} sobre {word}\n")
            })
            .collect();
        std::fs::write(path, content).unwrap();
        let others: Vec<_> = (0..9_900)
            .map(|n| omabot_store::MemoryDoc {
                entry_id: n.to_string(),
                text: format!("Nota externa {n} sobre brújula"),
                created_at_ms: n,
            })
            .collect();
        hub.db(|store| store.index_memory(other, &others)).unwrap();
        let run = || {
            hub.tools
                .call_as(&hub, &bot, "memory_list", json!({"query": "brujula"}))
        };
        let (_, data) = ok_result(run().await);
        assert_eq!(data["total"], 100);
        assert_eq!(data["entries"].as_array().unwrap().len(), 10);
        let mut samples = Vec::new();
        for _ in 0..200 {
            let start = std::time::Instant::now();
            let _ = std::hint::black_box(run().await);
            samples.push(start.elapsed());
        }
        samples.sort_unstable();
        println!(
            "memory_list: 10 000 indexadas, 100 propias, 10 resultados: p50={:?}, p95={:?}",
            samples[99], samples[189]
        );
    }

    #[tokio::test]
    async fn needs_the_memory_capability() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        assert!(!coordi.capabilities.iter().any(|c| c == CAP_MEMORY));
        assert!(coordi.capabilities.iter().any(|c| c == CAP_COORDINATION));
        let e = err_result(
            hub.tools
                .call_as(&hub, &coordi, "memory_add", json!({"text": "x"}))
                .await,
        );
        assert!(e.contains("capacidad"), "{e}");
    }

    #[tokio::test]
    async fn dedup_merge_full_error_and_fragment_edit() {
        let hub = Hub::for_tests();
        let lumi = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let call = |name: &'static str, args| {
            let (hub, bot) = (hub.clone(), lumi.clone());
            async move { hub.tools.call_as(&hub, &bot, name, args).await }
        };
        // Deduplicado (#376): la misma idea (otras mayúsculas, espacios, punto) no se añade.
        let (_, data) = ok_result(call("memory_add", json!({"text": "Vive en Lugo."})).await);
        let lugo = data["entry"]["id"].as_str().unwrap().to_owned();
        let (text, data) = ok_result(call("memory_add", json!({"text": "  vive en  LUGO "})).await);
        assert!(text.contains("No la he duplicado"), "{text}");
        assert_eq!(data["duplicate"], true);
        assert_eq!(data["entry"]["id"], lugo.as_str());
        assert_eq!(hub.bot_memory(lumi.id).unwrap().entries.len(), 1);

        // Edición por fragmento: cambia solo eso y conserva el resto.
        let (_, data) = ok_result(
            call(
                "memory_add",
                json!({"text": "Usa Rust 1.90 y despliega los viernes."}),
            )
            .await,
        );
        let rust = data["entry"]["id"].as_str().unwrap().to_owned();
        let e = err_result(
            call(
                "memory_edit",
                json!({"id": rust, "old": "1.8", "new": "1.91"}),
            )
            .await,
        );
        assert!(e.contains("no está"), "{e}");
        let e = err_result(call("memory_edit", json!({"id": rust, "old": "s", "new": "x"})).await);
        assert!(e.contains("veces"), "{e}");
        let (text, data) = ok_result(
            call(
                "memory_edit",
                json!({"id": rust, "old": "1.90", "new": "1.91"}),
            )
            .await,
        );
        assert!(text.contains("Corregido"), "{text}");
        assert_eq!(
            data["entry"]["text"],
            "Usa Rust 1.91 y despliega los viernes."
        );
        assert_eq!(data["entry"]["origin"], "bot");
        // Lo de la persona no se toca.
        let (person, _) = hub
            .add_memory(lumi.id, "Prefiere el té.", MemoryOrigin::Person)
            .unwrap();
        let e = err_result(
            call(
                "memory_edit",
                json!({"id": person.id, "old": "té", "new": "café"}),
            )
            .await,
        );
        assert!(e.contains("protege"), "{e}");

        // Fusionar: una nueva que resume dos, en una sola escritura.
        let ids: Vec<String> = hub
            .bot_memory(lumi.id)
            .unwrap()
            .entries
            .iter()
            .filter(|e| e.origin == Some(MemoryOrigin::Bot))
            .map(|e| e.id.clone())
            .collect();
        let (text, data) = ok_result(
            call(
                "memory_add",
                json!({"text": "Vive en Lugo; usa Rust 1.91.", "merge": ids}),
            )
            .await,
        );
        assert!(text.contains("Fusionadas"), "{text}");
        assert_eq!(data["merged"].as_array().unwrap().len(), 2);
        let mem = hub.bot_memory(lumi.id).unwrap();
        assert_eq!(mem.entries.len(), 2, "{:?}", mem.entries);
        let e = err_result(call("memory_add", json!({"text": "x", "merge": ["nope"]})).await);
        assert!(e.contains("no hay ninguna entrada"), "{e}");

        // Llena: el error dice cuánto falta y qué fusionar o archivar, con sus ids.
        let chunk = "b".repeat(MAX_MEMORY_ENTRY_CHARS - 10);
        let mut n = 0;
        let err = loop {
            match call("memory_add", json!({"text": format!("{n} {chunk}")})).await {
                r @ omabot_proto::Reply::ToolResult { is_error: true, .. } => break err_result(r),
                _ => n += 1,
            }
        };
        assert!(err.contains("faltan") && err.contains("bytes"), "{err}");
        assert!(err.contains("merge"), "{err}");
        let mem = hub.bot_memory(lumi.id).unwrap();
        let oldest: Vec<String> = mem
            .entries
            .iter()
            .filter(|e| !e.protected)
            .take(2)
            .map(|e| e.id.clone())
            .collect();
        assert!(
            err.contains(&oldest[0]) && err.contains(&oldest[1]),
            "{err}"
        );
        assert!(
            !err.contains(&person.id),
            "lo de la persona no se propone: {err}"
        );
        // Con merge cabe en la misma llamada.
        let (_, data) = ok_result(
            call(
                "memory_add",
                json!({"text": format!("{n} {chunk}"), "merge": oldest}),
            )
            .await,
        );
        assert_eq!(data["duplicate"], false);
    }

    #[tokio::test]
    async fn permanent_rules_go_to_instructions_and_temporary_ones_expire() {
        let hub = Hub::for_tests();
        let lumi = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let call = |name: &'static str, args| {
            let (hub, bot) = (hub.clone(), lumi.clone());
            async move { hub.tools.call_as(&hub, &bot, name, args).await }
        };
        // «A partir de ahora» no va a la memoria (#377)…
        let e = err_result(
            call(
                "memory_add",
                json!({"text": "A partir de ahora, responde en inglés."}),
            )
            .await,
        );
        assert!(e.contains("instructions_propose"), "{e}");
        assert!(hub.bot_memory(lumi.id).unwrap().entries.is_empty());
        // … sino a una propuesta de bot_update sobre sus instrucciones.
        let (text, data) = ok_result(
            call(
                "instructions_propose",
                json!({"rule": "Responde en inglés.", "reason": "La persona: «a partir de ahora, en inglés»."}),
            )
            .await,
        );
        assert!(text.contains("pendiente"), "{text}");
        assert_eq!(data["proposal"]["state"], "pending");
        assert_eq!(data["proposal"]["bot_id"], lumi.id.to_string());
        let pending = hub.bot_proposals(false, Some(lumi.id)).unwrap();
        assert_eq!(pending.len(), 1);
        // No se aplica hasta que la persona la acepta; entonces queda en AGENTS.md.
        let prompt = || hub.identity_sections(&lumi).unwrap_or_default();
        assert!(!prompt().contains("inglés"));
        hub.accept_bot_proposal(pending[0].id).unwrap();
        assert!(prompt().contains("- Responde en inglés."), "{}", prompt());

        // Con fin, sí va a la memoria con `until`, y sale del prompt al vencer.
        let today = crate::memory::today();
        let (_, data) = ok_result(
            call(
                "memory_add",
                json!({"text": "A partir de ahora y hasta hoy, sin emojis.", "until": today}),
            )
            .await,
        );
        assert_eq!(data["entry"]["until"], today.as_str());
        assert!(hub.identity_sections(&lumi).unwrap().contains("sin emojis"));
    }
}
