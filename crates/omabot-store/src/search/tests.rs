use std::sync::Arc;

use omabot_proto::{
    Author, Message, RoutineSession, RoutineTrigger, SearchHitKind, Task, TaskState, now_ms,
    parse_snippet, snippet_text,
};
use uuid::Uuid;

use super::*;
use crate::{ChannelFields, DB_FILE, migrations};

fn post(s: &Store, channel: ChannelId, author: Author, text: &str) -> Message {
    let m = Message {
        id: Uuid::now_v7(),
        channel_id: channel,
        author,
        text: text.into(),
        client_id: None,
        engine: None,
        model: None,
        notice_for: None,
        recipient_bot_id: None,
        in_reply_to: None,
        replies_to: None,
        created_at_ms: now_ms(),
        attachments: Vec::new(),
    };
    if s.schema_version().unwrap() < 64 {
        crate::tests::insert_legacy_message(s, &m);
    } else {
        s.insert_message(&m).unwrap();
    }
    m
}

fn find(s: &Store, query: &str) -> Vec<StoredHit> {
    let fts = fts_query(query).unwrap();
    s.search(&SearchQuery {
        fts: &fts,
        limit: 50,
        ..Default::default()
    })
    .unwrap()
}

fn marked(hit: &StoredHit) -> String {
    snippet_text(&parse_snippet(&hit.snippet), "«", "»")
}

#[test]
fn rejected_memory_refresh_keeps_the_old_index() {
    let s = Store::open_in_memory().unwrap();
    let bot = Uuid::now_v7();
    let doc = |text: &str| MemoryDoc {
        entry_id: text.into(),
        text: text.into(),
        created_at_ms: 0,
    };
    s.index_memory(bot, &[doc("brújula")]).unwrap();
    s.conn
        .execute_batch(
            "CREATE TRIGGER reject_update BEFORE INSERT ON search_docs
             BEGIN SELECT RAISE(ABORT, 'fallo sintético'); END;",
        )
        .unwrap();
    assert!(s.index_memory(bot, &[doc("mapa")]).is_err());
    assert_eq!(
        s.search_memory_entries(bot, "brujula", 10).unwrap(),
        ["brújula"]
    );
    assert!(s.search_memory_entries(bot, "mapa", 10).unwrap().is_empty());
}

#[test]
#[ignore = "medición manual, sin umbral dependiente de la máquina"]
fn benchmark_memory_search_10000() {
    let s = Store::open_in_memory().unwrap();
    let bot = Uuid::now_v7();
    let docs: Vec<_> = (0..10_000)
        .map(|n| MemoryDoc {
            entry_id: n.to_string(),
            text: if n % 100 == 0 {
                format!("Proyecto brújula, decisión de diseño {n}")
            } else {
                format!("Archivo de notas sobre transporte {n}")
            },
            created_at_ms: n,
        })
        .collect();
    s.index_memory(bot, &docs).unwrap();
    let run = || s.search_memory_entries(bot, "BRUJULA", docs.len()).unwrap();
    assert_eq!(run().len(), 100);
    let mut samples: Vec<_> = (0..200)
        .map(|_| {
            let start = std::time::Instant::now();
            let _ = std::hint::black_box(run());
            start.elapsed()
        })
        .collect();
    samples.sort_unstable();
    println!(
        "10 000 memorias, 100 resultados, 200 búsquedas: p50={:?}, p95={:?}",
        samples[99], samples[189]
    );
}

#[test]
fn query_builder_never_produces_fts_syntax() {
    assert_eq!(fts_query("  "), None);
    assert_eq!(fts_query("¿? -- ()"), None);
    assert_eq!(
        fts_query("qué decidimos").as_deref(),
        Some(r#""qué"* AND "decidimos"*"#)
    );
    assert_eq!(
        fts_query(r#""base de datos" a"#).as_deref(),
        Some(r#""base de datos" AND "a""#)
    );
    assert_eq!(
        fts_query("caché -redis").as_deref(),
        Some(r#""caché"* NOT "redis"*"#)
    );
    // Solo exclusiones: no hay nada que buscar.
    assert_eq!(fts_query("-redis"), None);
    // Operadores y comillas sueltas se buscan como texto.
    assert_eq!(
        fts_query(r#"NOT OR "abierta"#).as_deref(),
        Some(r#""NOT"* AND "OR"* AND "abierta""#)
    );

    // Ninguna entrada rara da error en SQLite.
    let s = Store::open_in_memory().unwrap();
    let ch = s.create_channel("pruebas").unwrap();
    post(&s, ch.id, Author::Human, "texto normal");
    for q in [
        "\"",
        "a\"b",
        "*",
        "col:valor",
        "x AND",
        "NEAR(a b)",
        "^inicio",
        "a + b",
        "-",
        "--x",
        "\"\"",
        "'",
        "😀 emoji",
        "c++",
        "{llaves}",
    ] {
        if let Some(fts) = fts_query(q) {
            s.search(&SearchQuery {
                fts: &fts,
                limit: 5,
                ..Default::default()
            })
            .unwrap_or_else(|e| panic!("«{q}» → {fts}: {e}"));
        }
    }
}

#[test]
fn messages_are_indexed_and_found_without_accents_or_case() {
    let s = Store::open_in_memory().unwrap();
    let ch = s.create_channel("equipo").unwrap();
    let bot = s.create_bot("Lumi", "fake").unwrap();
    let decision = post(
        &s,
        ch.id,
        Author::Human,
        "Al final decidimos usar SQLite para la caché de la canción.",
    );
    post(
        &s,
        ch.id,
        Author::Bot { bot_id: bot.id },
        "Apuntado: la migración va después del pingüino.",
    );
    // Solo adjuntos: nada que indexar.
    post(&s, ch.id, Author::Human, "");

    for q in [
        "CANCION", "cancion", "canción", "Caché", "cache", "decid", "sqlite",
    ] {
        let hits = find(&s, q);
        assert_eq!(hits.len(), 1, "«{q}»: {hits:?}");
        let h = &hits[0];
        assert_eq!(h.kind, SearchHitKind::Message);
        assert_eq!(h.ref_id, decision.id.to_string());
        assert_eq!(h.channel_id.as_deref(), Some(ch.id.to_string().as_str()));
        assert_eq!(h.author.as_deref(), Some("human"));
    }
    // La coincidencia sale marcada con el texto original (con su tilde).
    let hits = find(&s, "cancion");
    assert!(
        marked(&hits[0]).contains("«canción»"),
        "{}",
        marked(&hits[0])
    );

    // ñ y diéresis también se pliegan.
    let hits = find(&s, "PINGUINO migracion");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].author.as_deref(), Some("bot"));
    assert_eq!(hits[0].bot_id.as_deref(), Some(bot.id.to_string().as_str()));

    // Todas las palabras tienen que aparecer; la frase, seguida; la excluida, no.
    assert!(find(&s, "caché pingüino").is_empty());
    assert_eq!(find(&s, "\"decidimos usar\"").len(), 1);
    assert!(find(&s, "\"usar decidimos\"").is_empty());
    assert!(find(&s, "caché -sqlite").is_empty());
    assert_eq!(find(&s, "la -sqlite").len(), 1);
}

#[test]
fn the_index_filter_keeps_secrets_out() {
    let s = Store::open_in_memory().unwrap();
    s.set_index_filter(Arc::new(|t: &str| {
        t.replace("hunter2-clave", "[redactado]")
    }));
    let ch = s.create_channel("equipo").unwrap();
    post(
        &s,
        ch.id,
        Author::Human,
        "la contraseña es hunter2-clave, no la pierdas",
    );
    assert!(find(&s, "hunter2").is_empty());
    let hits = find(&s, "contraseña");
    assert_eq!(hits.len(), 1);
    assert!(!hits[0].snippet.contains("hunter2"), "{}", hits[0].snippet);
    assert!(
        hits[0].snippet.contains("[redactado]"),
        "{}",
        hits[0].snippet
    );

    // La memoria también pasa por el filtro.
    let bot = s.create_bot("Lumi", "fake").unwrap();
    s.index_memory(
        bot.id,
        &[MemoryDoc {
            entry_id: "m1".into(),
            text: "Su clave del wifi: hunter2-clave".into(),
            created_at_ms: 1,
        }],
    )
    .unwrap();
    assert!(find(&s, "hunter2").is_empty());
    assert_eq!(find(&s, "wifi").len(), 1);
}

#[test]
fn tasks_and_routines_follow_their_rows() {
    let s = Store::open_in_memory().unwrap();
    let bot = s.create_bot("Pixel", "fake").unwrap();
    let mut task = Task {
        id: Uuid::now_v7(),
        title: "Migrar la base de datos".into(),
        description: Some("Con copia previa.".into()),
        state: TaskState::Pending,
        repo: None,
        issue_number: None,
        assigned_bot_id: None,
        worktree_path: None,
        branch: None,
        pr_number: None,
        head_sha: None,
        created_by_bot_id: None,
        created_at_ms: now_ms(),
        updated_at_ms: now_ms(),
        waiting_for_check: None,
        note: None,
    };
    s.insert_task(&task).unwrap();
    let hits = find(&s, "migrar");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, SearchHitKind::Task);
    assert_eq!(hits[0].title, "Migrar la base de datos");
    assert!(hits[0].title_marked.contains('\u{2}'));
    assert_eq!(find(&s, "copia").len(), 1);

    // Cambiar el estado no toca el índice; cambiar el título y el asignado, sí.
    task.state = TaskState::InProgress;
    s.update_task(&task).unwrap();
    task.title = "Actualizar el esquema".into();
    task.assigned_bot_id = Some(bot.id);
    s.update_task(&task).unwrap();
    assert!(find(&s, "migrar").is_empty());
    let hits = find(&s, "esquema");
    assert_eq!(hits[0].bot_id.as_deref(), Some(bot.id.to_string().as_str()));

    let mut routine = omabot_proto::Routine {
        max_runs: None,
        engine: None,
        model: None,
        tools: None,
        approved_hash: None,
        id: Uuid::now_v7(),
        bot_id: bot.id,
        name: "Triaje matinal".into(),
        instruction: "Revisa las issues nuevas y etiquétalas.".into(),
        trigger: RoutineTrigger::Cron {
            expr: "0 9 * * *".into(),
            tz: None,
        },
        precheck: None,
        enabled: true,
        catch_up: true,
        created_by: None,
        proposal_id: None,
        next_run_ms: None,
        last_run_ms: None,
        last_status: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        session: RoutineSession::Continue,
        until_ms: None,
        fail_streak: 0,
    };
    s.save_routine(&routine).unwrap();
    assert_eq!(find(&s, "etiquetalas").len(), 1);
    // Guardarla otra vez (upsert) no la duplica.
    routine.name = "Triaje de tarde".into();
    s.save_routine(&routine).unwrap();
    let hits = find(&s, "triaje");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, SearchHitKind::Routine);
    assert_eq!(hits[0].title, "Triaje de tarde");
    s.delete_routine(routine.id).unwrap();
    assert!(find(&s, "triaje").is_empty());
}

#[test]
fn memory_is_replaced_per_bot() {
    let s = Store::open_in_memory().unwrap();
    let lumi = s.create_bot("Lumi", "fake").unwrap();
    let otro = s.create_bot("Otro", "fake").unwrap();
    let doc = |id: &str, text: &str| MemoryDoc {
        entry_id: id.into(),
        text: text.into(),
        created_at_ms: 1,
    };
    // El mismo id de entrada en dos bots no choca.
    s.index_memory(lumi.id, &[doc("e1", "Prefiere el té verde")])
        .unwrap();
    s.index_memory(otro.id, &[doc("e1", "Prefiere el café solo")])
        .unwrap();
    assert_eq!(find(&s, "prefiere").len(), 2);
    let hits = find(&s, "te verde");
    assert_eq!(hits[0].kind, SearchHitKind::Memory);
    assert_eq!(memory_entry_of(&hits[0].ref_id), "e1");
    assert_eq!(
        hits[0].bot_id.as_deref(),
        Some(lumi.id.to_string().as_str())
    );

    s.index_memory(lumi.id, &[doc("e2", "Vive en Vigo")])
        .unwrap();
    assert!(find(&s, "verde").is_empty());
    assert_eq!(find(&s, "vigo").len(), 1);
    assert_eq!(find(&s, "café").len(), 1);
    s.index_memory(lumi.id, &[]).unwrap();
    assert!(find(&s, "vigo").is_empty());
}

#[test]
fn skills_are_replaced_as_a_library_and_hidden_from_bots() {
    let s = Store::open_in_memory().unwrap();
    let lumi = s.create_bot("Lumi", "fake").unwrap();
    let doc = |name: &str, description: &str, body: &str| SkillDoc {
        name: name.into(),
        description: description.into(),
        body: body.into(),
        created_at_ms: 1,
    };
    s.index_skills(&[
        doc(
            "informe-semanal",
            "Prepara el informe de los lunes",
            "1. Junta las tareas cerradas.\n2. Resume la semana.",
        ),
        doc("pdf-tools", "Une y parte PDF", ""),
    ])
    .unwrap();
    let hits = find(&s, "tareas cerradas");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].kind, SearchHitKind::Skill);
    assert_eq!(hits[0].ref_id, "informe-semanal");
    assert_eq!(hits[0].title, "informe-semanal");
    assert!(hits[0].bot_id.is_none());
    // El nombre también se encuentra (es el título).
    assert_eq!(find(&s, "pdf").len(), 1);
    // Por tipo.
    let fts = fts_query("informe").unwrap();
    let only = s
        .search(&SearchQuery {
            fts: &fts,
            kind: Some(SearchHitKind::Skill),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(only.len(), 1);
    // Un bot que busca no ve la biblioteca.
    let as_bot = s
        .search(&SearchQuery {
            fts: &fts,
            owner: Some(lumi.id),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(as_bot.is_empty(), "{as_bot:?}");
    // Sustituir la biblioteca entera: lo que no está, sale.
    s.index_skills(&[doc("pdf-tools", "Une y parte PDF", "")])
        .unwrap();
    assert!(find(&s, "informe").is_empty());
    // Reconstruir el índice no las pierde.
    s.rebuild_search_index().unwrap();
    assert_eq!(find(&s, "pdf").len(), 1);
}

#[test]
fn migration_0034_keeps_the_index_and_its_triggers() {
    let tmp = crate::tests::tmp_dir("fts34");
    let dir = tmp.path().to_path_buf();
    let before = migrations::version_with("CREATE TABLE search_docs_new") - 1;
    let (ch_id, lumi_id);
    {
        let mut conn = rusqlite::Connection::open(dir.join(DB_FILE)).unwrap();
        register(&conn, &Default::default()).unwrap();
        migrations::apply_until(&mut conn, before).unwrap();
        let s = Store::raw(conn);
        let ch = s.create_channel("general").unwrap();
        ch_id = ch.id;
        post(
            &s,
            ch.id,
            Author::Human,
            "La reunión del martes va a las diez",
        );
        let lumi = s.create_bot("Lumi", "fake").unwrap();
        lumi_id = lumi.id;
        s.index_memory(
            lumi.id,
            &[MemoryDoc {
                entry_id: "e1".into(),
                text: "Prefiere el té verde".into(),
                created_at_ms: 1,
            }],
        )
        .unwrap();
    }
    let s = Store::open(&dir).unwrap();
    assert_eq!(s.schema_version().unwrap(), migrations::latest());
    // Lo que había se sigue encontrando…
    assert_eq!(find(&s, "reunion martes").len(), 1);
    let memory = find(&s, "te verde");
    assert_eq!(memory.len(), 1);
    assert_eq!(
        memory[0].bot_id.as_deref(),
        Some(lumi_id.to_string().as_str())
    );
    // …los disparadores siguen vivos…
    let m = post(&s, ch_id, Author::Human, "Mañana llueve en Vigo");
    assert_eq!(find(&s, "vigo").len(), 1);
    s.conn
        .execute("DELETE FROM messages WHERE id = ?1", [m.id.to_string()])
        .unwrap();
    assert!(find(&s, "vigo").is_empty());
    // …y caben las skills.
    s.index_skills(&[SkillDoc {
        name: "vigo".into(),
        description: "Guía de Vigo".into(),
        body: String::new(),
        created_at_ms: 1,
    }])
    .unwrap();
    assert_eq!(find(&s, "vigo")[0].kind, SearchHitKind::Skill);
}

#[test]
fn visibility_filters() {
    let s = Store::open_in_memory().unwrap();
    let lumi = s.create_bot("Lumi", "fake").unwrap();
    let otro = s.create_bot("Otro", "fake").unwrap();
    let lumi_dm = s.give_direct_channel(lumi.id).unwrap();
    let otro_dm = s.give_direct_channel(otro.id).unwrap();
    let general = s.create_channel("general").unwrap();
    let mut privado = ChannelFields::new("privado");
    privado.members = vec![otro.id];
    let privado = s.create_team_channel(&privado).unwrap();
    let mut con_lumi = ChannelFields::new("con-lumi");
    con_lumi.members = vec![lumi.id, otro.id];
    let con_lumi = s.create_team_channel(&con_lumi).unwrap();

    let mut visible = s.bot_visible_channels(lumi.id).unwrap();
    visible.sort();
    let mut expected = vec![lumi_dm.id, general.id, con_lumi.id];
    expected.sort();
    assert_eq!(visible, expected);
    assert!(!visible.contains(&otro_dm.id) && !visible.contains(&privado.id));

    for ch in [lumi_dm.id, otro_dm.id, general.id, privado.id, con_lumi.id] {
        post(&s, ch, Author::Human, "plan de despliegue");
    }
    s.index_memory(
        lumi.id,
        &[MemoryDoc {
            entry_id: "a".into(),
            text: "despliegue los viernes no".into(),
            created_at_ms: 1,
        }],
    )
    .unwrap();
    s.index_memory(
        otro.id,
        &[MemoryDoc {
            entry_id: "b".into(),
            text: "despliegue con cuidado".into(),
            created_at_ms: 1,
        }],
    )
    .unwrap();
    let fts = fts_query("despliegue").unwrap();
    let as_lumi = s
        .search(&SearchQuery {
            fts: &fts,
            channels: Some(&visible),
            owner: Some(lumi.id),
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    // Tres canales y su memoria; nada de Otro.
    assert_eq!(as_lumi.len(), 4, "{as_lumi:?}");
    assert!(as_lumi.iter().all(|h| h.kind != SearchHitKind::Memory
        || h.bot_id.as_deref() == Some(lumi.id.to_string().as_str())));
    let only_memory = s
        .search(&SearchQuery {
            fts: &fts,
            kind: Some(SearchHitKind::Memory),
            owner: Some(lumi.id),
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(only_memory.len(), 1);
    // La persona lo ve todo.
    assert_eq!(find(&s, "despliegue").len(), 7);
}

#[test]
fn messages_around_a_hit() {
    let s = Store::open_in_memory().unwrap();
    let ch = s.create_channel("largo").unwrap();
    let other = s.create_channel("otro").unwrap();
    let ids: Vec<MessageId> = (0..30)
        .map(|i| post(&s, ch.id, Author::Human, &format!("mensaje {i}")).id)
        .collect();
    post(&s, other.id, Author::Human, "de otro canal");
    let (channel, around) = s.messages_around(ids[10], 3, 100).unwrap().unwrap();
    assert_eq!(channel, ch.id);
    assert_eq!(around.len(), 3 + 20);
    assert_eq!(around[0].id, ids[7]);
    assert_eq!(around[3].id, ids[10]);
    assert_eq!(around.last().unwrap().id, ids[29]);
    // Con tope: menos de después.
    let (_, around) = s.messages_around(ids[10], 3, 6).unwrap().unwrap();
    let got: Vec<_> = around.iter().map(|m| m.id).collect();
    assert_eq!(got, ids[7..13].to_vec());
    // Al principio del canal no hay más antes.
    let (_, around) = s.messages_around(ids[0], 5, 3).unwrap().unwrap();
    assert_eq!(around[0].id, ids[0]);
    assert!(s.messages_around(Uuid::now_v7(), 3, 10).unwrap().is_none());
}

#[test]
fn migration_indexes_what_was_there_through_the_filter() {
    let tmp = crate::tests::tmp_dir("fts");
    let dir = tmp.path().to_path_buf();
    let before = migrations::version_with("CREATE TABLE search_docs") - 1;
    let ch_id;
    {
        let mut conn = rusqlite::Connection::open(dir.join(DB_FILE)).unwrap();
        migrations::apply_until(&mut conn, before).unwrap();
        let s = Store::raw(conn);
        let ch = s.create_channel("general").unwrap();
        ch_id = ch.id;
        post(
            &s,
            ch.id,
            Author::Human,
            "Recordatorio: la reunión del martes.",
        );
        post(
            &s,
            ch.id,
            Author::Human,
            "Mi token es zz-secreto-zz, guárdalo",
        );
        let bot = s.create_bot("Pixel", "fake").unwrap();
        let mut t = Task {
            id: Uuid::now_v7(),
            title: "Ordenar el almacén".into(),
            description: None,
            state: TaskState::Pending,
            repo: None,
            issue_number: None,
            assigned_bot_id: Some(bot.id),
            worktree_path: None,
            branch: None,
            pr_number: None,
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 5,
            updated_at_ms: 5,
            waiting_for_check: None,
            note: None,
        };
        s.insert_task(&t).unwrap();
        t.id = Uuid::now_v7();
        t.title = "Otra".into();
        s.insert_task(&t).unwrap();
    }
    let s = Store::open_with_filter(
        &dir,
        Some(Arc::new(|t: &str| {
            t.replace("zz-secreto-zz", "[redactado]")
        })),
    )
    .unwrap();
    let hits = find(&s, "reunion martes");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].channel_id, Some(ch_id.to_string()));
    assert!(find(&s, "secreto").is_empty());
    assert_eq!(find(&s, "guárdalo").len(), 1);
    assert_eq!(find(&s, "almacen").len(), 1);
    // Reconstruir deja lo mismo.
    assert_eq!(s.rebuild_search_index().unwrap(), 4);
    assert_eq!(find(&s, "almacen").len(), 1);
    assert!(find(&s, "secreto").is_empty());
}

/// Criterio de #129: 100 000 mensajes, una búsqueda en menos de 50 ms. Lento de preparar en
/// debug: `cargo test -p omabot-store --release -- --ignored search_100k`.
#[test]
#[ignore]
fn search_100k_messages_under_50ms() {
    let s = Store::open_in_memory().unwrap();
    let ch = s.create_channel("grande").unwrap();
    let words = [
        "despliegue",
        "caché",
        "migración",
        "revisión",
        "tarea",
        "bot",
        "canal",
        "rutina",
        "memoria",
        "error",
        "prueba",
        "issue",
        "rama",
        "commit",
        "servidor",
        "cliente",
        "protocolo",
        "índice",
        "búsqueda",
        "mensaje",
    ];
    let tx = s.conn.unchecked_transaction().unwrap();
    {
        let mut st = tx
            .prepare(
                "INSERT INTO messages (id, channel_id, author_kind, text, created_at_ms)
                 VALUES (?1, ?2, 'human', ?3, ?4)",
            )
            .unwrap();
        let mut seed = 7u64;
        for i in 0..100_000u64 {
            let mut text = String::new();
            for _ in 0..12 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                text.push_str(words[(seed >> 33) as usize % words.len()]);
                text.push(' ');
            }
            text.push_str(&format!("número {i}"));
            st.execute(rusqlite::params![
                Uuid::now_v7().to_string(),
                ch.id.to_string(),
                text,
                i as i64
            ])
            .unwrap();
        }
    }
    tx.commit().unwrap();
    for q in [
        "despliegue cache",
        "\"revision tarea\"",
        "indi",
        "99999",
        "protocolo -error",
    ] {
        let fts = fts_query(q).unwrap();
        let start = std::time::Instant::now();
        let hits = s
            .search(&SearchQuery {
                fts: &fts,
                limit: 20,
                ..Default::default()
            })
            .unwrap();
        let took = start.elapsed();
        eprintln!("«{q}»: {} resultados en {took:?}", hits.len());
        assert!(!hits.is_empty(), "{q}");
        assert!(took.as_millis() < 50, "«{q}» tardó {took:?}");
    }
}
