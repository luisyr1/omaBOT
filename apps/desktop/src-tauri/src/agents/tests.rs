//! Carpetas inventadas y completas. Nunca las de quien pasa las pruebas.

use super::*;
use std::fs;
use std::os::unix::fs::symlink;

const KEY: &str = "sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// Texto y si es del diario, que es lo que miran casi todas las pruebas.
fn notes_of(raw: &Raw) -> Vec<(String, bool)> {
    raw.notes
        .iter()
        .map(|n| (n.piece.text.clone(), n.diary))
        .collect()
}

fn about_of(raw: &Raw) -> Vec<String> {
    raw.about.iter().map(|p| p.text.clone()).collect()
}

fn folder(path: &Path, home: Option<&Path>) -> Result<Reading, String> {
    // Pruebas del formato por separado. La lectura real exige CheckOriginal.
    let mut reading = read_folder(path, home, &Arc::default())?;
    for raw in &mut reading.agents {
        for doc in std::mem::take(&mut raw.documents) {
            raw.prepare(doc);
        }
        raw.tell_dropped();
    }
    Ok(reading)
}

fn put(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn openclaw(home: &Path) -> PathBuf {
    let root = home.join(".openclaw");
    put(
        &root,
        "openclaw.json",
        &format!(
            r#"{{
  // Así la deja su asistente
  agents: {{
    defaults: {{ workspace: "~/.openclaw/workspace" }},
    entries: {{
      main: {{ identity: {{ name: "Lola" }} }},
      tienda: {{ workspace: "~/.openclaw/workspace-tienda", name: "Vera" }},
      lejos: {{ workspace: "/srv/otro/agente" }},
      malo: {{ workspace: "~/.openclaw/../.ssh" }},
    }},
  }},
  channels: {{ telegram: {{ botToken: "{KEY}" }}, whatsapp: {{}} }},
}}"#
        ),
    );
    put(&root, ".env", &format!("ANTHROPIC_API_KEY={KEY}"));
    put(&root, "credentials/telegram.json", KEY);
    put(&root, "agents/main/sessions/uno.jsonl", "privado");
    put(&root, "cron/jobs.json", "{}");
    let main = "workspace";
    put(
        &root,
        "workspace/IDENTITY.md",
        "# IDENTITY.md - Who Am I?\n\n- **Name:** Lola\n- **Creature:** una zorra lista\n- **Vibe:** directa y cálida\n- **Emoji:** 🦊\n",
    );
    put(
        &root,
        "workspace/SOUL.md",
        "# SOUL.md\n\nVas al grano y tienes sentido del humor.\n",
    );
    put(
        &root,
        "workspace/AGENTS.md",
        "# AGENTS.md\n\n## Cada sesión\n\n1. Lee `SOUL.md`.\n2. Lee `USER.md`.\n\n## Seguridad\n\n- Don't exfiltrate private data. Ever.\n- Don't run destructive commands without asking.\n- `trash` > `rm`\n",
    );
    put(
        &root,
        "workspace/USER.md",
        "# USER.md\n\n- **Name:** Ana\n- **Timezone:** Europe/Madrid\n\n## Context\n\nLleva una tienda de cerámica.\n",
    );
    put(
        &root,
        "workspace/MEMORY.md",
        "# MEMORY.md\n\n## Proyectos\n\n- La reforma del taller empieza en marzo.\n- El horno nuevo llega el día 12.\n\n## Gustos\n\n- Prefiere los resúmenes con puntos.\n",
    );
    put(
        &root,
        "workspace/memory/2026-12-01.md",
        "- Pedimos el horno.\n",
    );
    put(
        &root,
        "workspace/memory/2026-12-02.md",
        "- Llamó el fontanero.\n",
    );
    put(&root, "workspace/HEARTBEAT.md", "Mira el correo.");
    put(&root, "workspace/TOOLS.md", "ssh casa");
    put(
        &root,
        &format!("{main}/skills/resumen-semanal/SKILL.md"),
        "---\nname: resumen-semanal\ndescription: Prepara el resumen de ventas de la semana.\n---\n\n1. Junta las ventas.\n2. Escribe tres líneas.\n",
    );
    put(
        &root,
        "workspace/skills/resumen-semanal/plantilla.md",
        "# Semana\n",
    );
    put(&root, "workspace/skills/resumen-semanal/.env", KEY);
    fs::write(
        root.join("workspace/skills/resumen-semanal/foto.png"),
        b"\x89PNG\0",
    )
    .unwrap();
    put(
        &root,
        "workspace-tienda/SOUL.md",
        "Atiendes con paciencia.\n",
    );
    fs::create_dir_all(root.join("workspace-vacio")).unwrap();
    root
}

fn hermes(home: &Path) -> PathBuf {
    let root = home.join(".hermes");
    put(
        &root,
        "config.yaml",
        &format!(
            "model:\n  default: x\n  api_key: {KEY}\nmcp_servers:\n  notas:\n    command: npx\ntelegram:\n  allowed: []\n"
        ),
    );
    put(&root, ".env", KEY);
    put(&root, "auth.json", KEY);
    fs::write(root.join("state.db"), b"SQLite\0").unwrap();
    put(&root, "sessions/uno.json", "privado");
    put(&root, "SOUL.md", "Eres tranquilo y preciso.\n");
    put(&root, "AGENTS.md", "Escribe siempre en español.\n");
    put(
        &root,
        "memories/MEMORY.md",
        "Usa Linux.\n§\nEl proyecto se llama Faro.\nVa por la fase 2.\n",
    );
    put(
        &root,
        "memories/USER.md",
        "Se llama Ana.\n§\nTrabaja por las mañanas.\n",
    );
    put(
        &root,
        "skills/productividad/actas/SKILL.md",
        "---\nname: actas\ndescription: >\n  Redacta el acta\n  de una reunión.\nmetadata:\n  hermes:\n    tags: [a]\n---\n\nPasos.\n",
    );
    put(
        &root,
        "profiles/estudio/SOUL.md",
        "Explicas con ejemplos.\n",
    );
    put(&root, "profiles/estudio/.env", KEY);
    root
}

#[test]
fn doubtful_skill_without_refusal_hides_the_entire_source() {
    let marker = "marcadorprivado";
    let checked = CheckedSkill {
        name: marker.into(),
        description: marker.into(),
        body: marker.into(),
        warning: marker.into(),
        doubt: marker.into(),
        ..CheckedSkill::default()
    };
    let source = ImportedSkill {
        name: marker.into(),
        text: marker.into(),
        files: vec![ImportedFile {
            path: format!("{marker}.md"),
            text: marker.into(),
        }],
        confirmed: true,
    };
    let preview = Skill::from_review(checked, source, 1);
    assert!(!preview.checked.refused.is_empty());
    assert!(preview.source.files.is_empty() && !preview.source.confirmed);
    assert!(!serde_json::to_string(&preview).unwrap().contains(marker));
}

#[test]
fn oversized_skill_never_exposes_unchecked_names() {
    let marker = "marcador-de-prueba";
    let source = ImportedSkill {
        name: marker.into(),
        text: "x".repeat(REQUEST_BYTES),
        ..ImportedSkill::default()
    };
    let rejected = oversized_skill(&source, 0).unwrap();
    assert!(!rejected.checked.refused.is_empty());
    assert!(!serde_json::to_string(&rejected).unwrap().contains(marker));
}

#[test]
fn labels_and_values_stay_together_across_blank_lines_and_bullets() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    put(&root, "USER.md", "Prefiere el té.\n\n## Casa\nTortuga4481");
    for (text, line) in [
        ("Contraseña:\n\ngatoverde", 3),
        ("- **Contraseña:**\n\n- gatoverde", 3),
        ("- Contraseña:\n- gatoverde", 2),
    ] {
        put(&root, "MEMORY.md", text);
        let reading = folder(&root, Some(home.path())).unwrap();
        let agent = &reading.agents[0];
        assert_eq!(notes_of(agent), [("Contraseña:\ngatoverde".into(), false)]);
        assert_eq!(agent.notes[0].piece.lines, [1, line]);
        assert_eq!(about_of(agent), ["Prefiere el té.\nCasa: Tortuga4481"]);
    }
}

#[test]
fn private_skill_files_and_groups_are_never_offered() {
    let home = tempfile::tempdir().unwrap();
    let root = openclaw(home.path());
    let skills = root.join("workspace/skills");
    for path in [
        "logs/oculta/SKILL.md",
        "grupo/sessions/SKILL.md",
        "resumen-semanal/sessions/historial.txt",
        "resumen-semanal/apoyo/logs/salida.txt",
        "resumen-semanal/historial.jsonl",
        "resumen-semanal/salida.LOG",
        "resumen-semanal/secrets.json",
        "resumen-semanal/apoyo/SECRETS.yaml",
        "resumen-semanal/secrets.yml",
        "resumen-semanal/apoyo/credentials.yaml",
        "resumen-semanal/apoyo/CREDENTIALS.yml",
        "resumen-semanal/apoyo/secrets.json",
        "resumen-semanal/tokens.yaml",
        "resumen-semanal/apoyo/TOKENS.yml",
    ] {
        put(&skills, path, "marcador privado");
    }
    let reading = folder(&root, Some(home.path())).unwrap();
    let skills = &reading.agents[0].skills;
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].0.files.len(), 1);
    assert!(
        !serde_json::to_string(&skills)
            .unwrap()
            .contains("marcador privado")
    );
}

#[test]
fn shared_skills_with_different_support_are_kept() {
    let home = tempfile::tempdir().unwrap();
    let root = openclaw(home.path());
    let shared = "skills/resumen-semanal";
    for file in ["SKILL.md", "plantilla.md"] {
        let path = format!("{shared}/{file}");
        let text = fs::read_to_string(root.join("workspace").join(&path)).unwrap();
        put(&root, &path, &text);
    }
    let count = || {
        folder(&root, Some(home.path())).unwrap().agents[0]
            .skills
            .len()
    };
    assert_eq!(count(), 1);
    put(&root, &format!("{shared}/plantilla.md"), "Otra plantilla");
    assert_eq!(count(), 2);
}

#[test]
fn proposals_and_origin_do_not_disclose_the_configuration_or_path() {
    let home = tempfile::tempdir().unwrap();
    let claw = openclaw(home.path());
    let other = hermes(home.path());
    put(
        &claw,
        "openclaw.json",
        r#"{"mcp":{"servers":{"uno":{"command":"privado"},"dos":{}}}}"#,
    );
    put(
        &other,
        "config.yaml",
        "mcp_servers:\n  uno:\n    command: privado\n  dos: {}\n",
    );
    for root in [&claw, &other] {
        put(
            root,
            "cron/jobs.json",
            r#"{"jobs":[{"name":"privado"},{"command":"privado"}]}"#,
        );
        let reading = folder(root, Some(home.path())).unwrap();
        let agent = &reading.agents[0];
        let proposals = serde_json::to_string(&agent.could).unwrap();
        for i in 1..=2 {
            assert!(proposals.contains(&format!("tarea {i} ")));
            assert!(proposals.contains(&format!("servidor MCP {i} ")));
        }
        assert!(!proposals.contains("privado"));
        let again = folder(root, Some(home.path())).unwrap();
        assert_eq!(again.agents[0].origin, agent.origin);
        let request = Request::Earlier {
            origins: vec![agent.origin.clone()],
        };
        assert!(
            !serde_json::to_string(&request)
                .unwrap()
                .contains(root.to_string_lossy().as_ref())
        );
        assert_eq!(agent.origin.len(), 64);
    }
}

#[test]
fn openclaw_folder_is_read_agent_by_agent() {
    let home = tempfile::tempdir().unwrap();
    let root = openclaw(home.path());
    let reading = folder(&root, Some(home.path())).unwrap();
    assert_eq!(reading.kind, "openclaw");
    let names: Vec<_> = reading.agents.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Lola", "Agente 2"]);
    let text = reading.remarks.join("\n");
    assert!(
        text.contains("2 agentes que se guardan en otras carpetas"),
        "{text}"
    );
    assert!(text.contains("vacías"), "{text}");
    let lola = &reading.agents[0];
    assert!(lola.soul.contains("sentido del humor") && lola.soul.contains("Estilo: directa"));
    assert!(lola.instructions.contains("Don't exfiltrate"));
    assert_eq!(
        notes_of(lola),
        [
            (
                "Proyectos: La reforma del taller empieza en marzo.".to_owned(),
                false
            ),
            (
                "Proyectos: El horno nuevo llega el día 12.".to_owned(),
                false
            ),
            (
                "Gustos: Prefiere los resúmenes con puntos.".to_owned(),
                false
            ),
            ("2026-12-02: Llamó el fontanero.".to_owned(), true),
            ("2026-12-01: Pedimos el horno.".to_owned(), true),
        ]
    );
    assert_eq!(lola.about.len(), 1);
    let (skill, skipped) = &lola.skills[0];
    assert_eq!(skill.name, "resumen-semanal");
    assert_eq!(skill.files.len(), 1);
    assert_eq!(skill.files[0].path, "plantilla.md");
    assert_eq!(*skipped, 2, "la clave y la foto");
    assert!(
        lola.could
            .iter()
            .any(|c| c.what.contains("Telegram, WhatsApp"))
    );
    assert!(
        lola.could
            .iter()
            .any(|c| c.what == "Hacer tareas a una hora")
    );
    let left: String = lola
        .left
        .iter()
        .map(|l| format!("{}: {}\n", l.what, l.why))
        .collect();
    for reason in [
        "2 entradas omitidas: Claves y sesiones",
        "Conversaciones y bases de datos",
        "Tareas programadas",
        "Repasos cada cierto rato",
        "Apuntes técnicos",
    ] {
        assert!(left.contains(reason), "falta {reason} en:\n{left}");
    }
}

#[test]
fn hermes_folder_is_read_with_its_profiles() {
    let home = tempfile::tempdir().unwrap();
    let root = hermes(home.path());
    let reading = folder(&root, Some(home.path())).unwrap();
    assert_eq!(reading.kind, "hermes");
    let names: Vec<_> = reading.agents.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Hermes", "Perfil 1"]);
    let main = &reading.agents[0];
    assert_eq!(main.notes.len(), 2);
    assert_eq!(
        main.notes[1].piece.text,
        "El proyecto se llama Faro.\nVa por la fase 2."
    );
    assert_eq!(main.notes[1].piece.lines, [3, 4]);
    assert_eq!(about_of(main), ["Se llama Ana.\nTrabaja por las mañanas."]);
    assert_eq!(main.skills[0].0.name, "actas");
    assert!(main.could.iter().any(|c| c.what.contains("servidor MCP 1")));
    let left = serde_json::to_string(&main.left).unwrap();
    assert!(left.contains("Claves y sesiones") && left.contains("Conversaciones"));
}

#[test]
fn root_exclusions_never_disclose_private_or_link_names() {
    let home = tempfile::tempdir().unwrap();
    for root in [openclaw(home.path()), hermes(home.path())] {
        put(&root, "tokens.marcadorprivado", "dato inventado");
        symlink("destino", root.join("marcadorenlace")).unwrap();
        let reading = folder(&root, Some(home.path())).unwrap();
        let left = serde_json::to_string(&reading.agents[0].left).unwrap();
        assert!(left.contains("3 entradas omitidas") && left.contains("Son enlaces"));
        assert!(!left.contains("marcador"));
    }
}

#[test]
fn name_and_formatted_soul_reach_review_intact() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    let name = "DB_PASSWORD=luna de papel";
    let soul = "- **DB__PASSWORD:**\nluna de papel";
    put(&root, "SOUL.md", soul);
    for original in [name.to_owned(), format!("{} {name}", "a".repeat(42))] {
        put(&root, "IDENTITY.md", &format!("Name: {original}"));
        let reading = folder(&root, Some(home.path())).unwrap();
        let agent = &reading.agents[0];
        assert_eq!(agent.name, original);
        assert_eq!(agent.soul, soul);
    }
}

#[test]
fn keys_never_come_out_and_the_folder_stays_the_same() {
    let home = tempfile::tempdir().unwrap();
    for root in [openclaw(home.path()), hermes(home.path())] {
        let before = snapshot(&root);
        let reading = folder(&root, Some(home.path())).unwrap();
        for a in &reading.agents {
            let all = format!(
                "{:?}{}{}{:?}{:?}{}{:?}{:?}{}",
                a.name,
                a.soul,
                a.instructions,
                notes_of(a),
                about_of(a),
                a.skills
                    .iter()
                    .map(|(s, _)| serde_json::to_string(s).unwrap())
                    .collect::<String>(),
                a.could,
                a.left,
                reading.remarks.join("")
            );
            assert!(!all.contains("sk-ant") && !all.contains("privado"));
        }
        assert_eq!(before, snapshot(&root));
    }
}

/// Rutas, tamaños y fechas de cambio de todo el árbol.
fn snapshot(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in fs::read_dir(root).unwrap().flatten() {
        let m = e.metadata().unwrap();
        out.push(format!(
            "{:?} {} {:?}",
            e.path(),
            m.len(),
            m.modified().unwrap()
        ));
        if m.is_dir() {
            out.extend(snapshot(&e.path()));
        }
    }
    out.sort();
    out
}

#[test]
fn traps_are_left_out_and_told() {
    let home = tempfile::tempdir().unwrap();
    let root = openclaw(home.path());
    put(home.path(), "fuera.md", "secreto de otro sitio");
    let work = root.join("workspace");
    for name in ["SOUL.md", "MEMORY.md"] {
        fs::remove_file(work.join(name)).unwrap();
    }
    symlink(home.path().join("fuera.md"), work.join("SOUL.md")).unwrap();
    fs::hard_link(home.path().join("fuera.md"), work.join("MEMORY.md")).unwrap();
    fs::write(work.join("AGENTS.md"), b"\x7fELF\0\0").unwrap();
    fs::write(work.join("USER.md"), "x".repeat(DOC + 1)).unwrap();
    symlink(home.path(), work.join("skills/etc")).unwrap();
    put(&work, "raro\u{202e}\u{200b}<img src=x>.md", "x");
    put(&root, "openclaw.json", "{ agents: [[[[");
    let reading = folder(&root, Some(home.path())).unwrap();
    assert!(reading.remarks[0].contains("No se ha entendido openclaw.json"));
    let a = &reading.agents[0];
    assert_eq!(
        a.soul.trim(),
        "- Qué soy: una zorra lista\n- Estilo: directa y cálida\n- Emoji: 🦊"
    );
    assert!(a.instructions.is_empty() && a.about.is_empty());
    assert!(a.notes.iter().all(|n| n.diary));
    for name in ["SOUL.md", "MEMORY.md", "AGENTS.md", "USER.md"] {
        assert_eq!(
            a.left.iter().filter(|l| l.what == name).count(),
            1,
            "{name}"
        );
    }
    assert!(!format!("{:?}", a.left).contains("img"));

    // Una carpeta de agente que es un enlace no se sigue.
    fs::rename(&work, home.path().join("w")).unwrap();
    symlink(home.path().join("w"), &work).unwrap();
    let reading = folder(&root, Some(home.path())).unwrap();
    assert!(reading.agents.iter().all(|a| a.name != "Lola"));
}

#[test]
fn other_folders_are_explained() {
    let home = tempfile::tempdir().unwrap();
    let fails = |path: &Path| folder(path, Some(home.path())).err().unwrap();
    assert!(fails(&home.path().join("nada")).contains("no existe"));
    assert_eq!(fails(home.path()), NOT_AN_AGENT);
    put(
        home.path(),
        "proyecto/AGENTS.md",
        "Instrucciones de un repositorio",
    );
    assert_eq!(fails(&home.path().join("proyecto")), NOT_AN_AGENT);
    fs::create_dir_all(home.path().join("medio/workspace")).unwrap();
    let reading = folder(&home.path().join("medio"), None).unwrap();
    assert!(reading.agents.is_empty() && !reading.remarks.is_empty());
    fs::create_dir_all(home.path().join("h/memories")).unwrap();
    assert!(fails(&home.path().join("h")).contains("a medias"));
    // La carpeta de un solo agente también vale, y una copia de otra parte.
    let root = openclaw(home.path());
    let one = folder(&root.join("workspace"), Some(home.path())).unwrap();
    assert_eq!(one.agents[0].name, "Lola");
    let copy = home.path().join("copia");
    fs::rename(&root, &copy).unwrap();
    assert_eq!(folder(&copy, Some(home.path())).unwrap().agents.len(), 2);
}

#[test]
fn detecting_only_looks_for_the_folder() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join(".openclaw")).unwrap();
    let found = |hermes| -> Vec<bool> {
        places(Some(home.path()), hermes)
            .iter()
            .map(|p| p.found)
            .collect()
    };
    assert_eq!(found(None), [true, false]);
    fs::create_dir(home.path().join("otro")).unwrap();
    assert_eq!(found(Some(home.path().join("otro"))), [true, true]);
    assert_eq!(found(Some("relativa".into())), [true, false]);
}

#[tokio::test]
async fn without_a_daemon_that_reviews_it_nothing_is_read() {
    let home = tempfile::tempdir().unwrap();
    let root = openclaw(home.path());
    let error = read(
        &home.path().join("no-hay"),
        &root.display().to_string(),
        None,
        Arc::default(),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error, "No hay conexión con omaBOT.");
    let error = read(Path::new("/x"), "relativa", None, Arc::default())
        .await
        .err()
        .unwrap();
    assert!(error.contains("ruta entera"));
}

#[tokio::test]
async fn rejected_profile_name_cannot_return_in_folder_metadata() {
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    let marker = "marcadorperfilprivado";
    put(&root, "config.yaml", "{}");
    put(
        &root,
        &format!("profiles/{marker}/SOUL.md"),
        "antes\n## Password\nluna de papel\ndespués",
    );
    let places = places(Some(home.path()), Some(root.join("profiles").join(marker)));
    assert!(!serde_json::to_string(&places).unwrap().contains(marker));
    let socket = home.path().join("doble.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (input, mut output) = stream.into_split();
        let mut lines = BufReader::new(input).lines();
        let mut texts = vec![CheckedText::default(); 4];
        texts[1].text = "Perfil 1".into();
        for (id, reply) in [
            (1, json!({"capabilities": [AGENT_IMPORT_CAPABILITY]})),
            (
                2,
                json!(Reply::Original {
                    exposure: Exposure::Review
                }),
            ),
            (
                3,
                json!(Reply::Checked {
                    texts,
                    together: String::new()
                }),
            ),
            (4, json!(Reply::Earlier { imports: vec![] })),
        ] {
            let line = lines.next_line().await.unwrap().unwrap();
            assert!(!line.contains(marker));
            assert_eq!(line.contains("luna de papel"), id == 2);
            let wire = json!({"kind":"reply", "id":id, "reply":reply});
            output
                .write_all(format!("{wire}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let preview = read(&socket, &root.to_string_lossy(), None, Arc::default())
        .await
        .unwrap();
    server.await.unwrap();
    assert_eq!(preview.agents.len(), 1);
    assert_eq!(preview.agents[0].name, "Perfil 1");
    assert_eq!(preview.agents[0].protected.len(), 1);
    assert!(preview.agents[0].soul.text.is_empty());
    let wire = serde_json::to_string(&preview).unwrap();
    assert!(!wire.contains(marker) && !wire.contains(root.to_string_lossy().as_ref()));
    for hidden in ["antes", "Password", "luna de papel", "después"] {
        assert!(!wire.contains(hidden));
    }
}

#[test]
fn identity_heading_and_memory_block_reach_the_detector_intact() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    put(&root, "IDENTITY.md", "## Password\nluna de papel");
    for indicator in ["|", ">-2 # comentario"] {
        let memory = format!("DB_PASSWORD: {indicator}\n  luna de papel\n\n  - otra línea");
        put(&root, "MEMORY.md", &memory);
        let reading = folder(&root, None).unwrap();
        let agent = &reading.agents[0];
        assert_eq!(agent.soul.trim(), "- ## Password\n- luna de papel");
        assert_eq!(notes_of(agent), [(memory, false)]);
    }
}

/// De punta a punta con un omabotd de verdad y motor falso. Hace falta que este programa se llame
/// `omabot-desktop` y esté junto a `omabotd`, así que se lanza a mano: ver `docs/traer-agentes.md`.
#[tokio::test]
#[ignore = "necesita un omabotd de prueba en OMABOT_SOCKET"]
async fn round_trip_with_a_real_daemon() {
    let socket = PathBuf::from(std::env::var_os("OMABOT_SOCKET").unwrap());
    let home = tempfile::tempdir().unwrap();
    let mut made = Vec::new();
    let sample = home.path().join("muestra");
    put(
        &sample,
        "IDENTITY.md",
        "- **Name:** DB_PASSWORD=luna de papel\n## Password\nluna de papel",
    );
    put(&sample, "SOUL.md", "- **DB__PASSWORD:**\nluna de papel");
    put(
        &sample,
        "MEMORY.md",
        "DB_PASSWORD: |\n  luna de papel\n\n## Casa\nTortuga4481\n\nContraseña:\n\ngatoverde\n\n- **Contraseña:**\n- gatoverde",
    );
    put(
        &sample,
        "USER.md",
        "Prefiere el té.\n\n## Casa\nTortuga4481",
    );
    let preview = read(
        &socket,
        &sample.display().to_string(),
        Some(home.path().into()),
        Arc::default(),
    )
    .await
    .unwrap();
    let first = &preview.agents[0];
    assert_eq!(first.name, "Agente 1");
    assert!(first.soul.text.is_empty() && first.notes.is_empty() && first.about.is_empty());
    assert_eq!(first.protected.len(), 4);
    assert!(
        !serde_json::to_string(&preview)
            .unwrap()
            .contains("gatoverde")
    );
    for (root, name) in [
        (openclaw(home.path()), "Lola"),
        (hermes(home.path()), "Hermes"),
    ] {
        put(&root, "tokens.marcadorprivado", "dato inventado");
        symlink("destino", root.join("marcadorenlace")).unwrap();
        if name == "Lola" {
            put(&root, "workspace/memory/marcadordiario.md", KEY);
            symlink("destino", root.join("workspace/memory/marcadormemoria")).unwrap();
        } else {
            symlink("destino", root.join("profiles/marcadorperfil")).unwrap();
            symlink("destino", root.join("memories/marcadormemoria")).unwrap();
        }
        let typed = root.display().to_string();
        let folder = read(&socket, &typed, Some(home.path().into()), Arc::default())
            .await
            .unwrap();
        let wire = serde_json::to_string(&folder).unwrap();
        assert!(!wire.contains("marcadorprivado") && !wire.contains("marcadorenlace"));
        assert!(!wire.contains("marcadordiario") && !wire.contains("marcadorperfil"));
        assert!(!wire.contains("marcadormemoria"));
        let found = &folder.agents[0];
        assert_eq!(found.name, name);
        assert!(found.earlier.is_empty() && found.skills[0].checked.refused.is_empty());
        for text in [&found.soul, &found.instructions] {
            assert!(
                !text.blocked && text.secret_at.is_empty() && text.doubt.is_empty(),
                "{}",
                text.warning
            );
        }
        let agent = ImportedAgent {
            origin: found.origin.clone(),
            again: false,
            name: found.name.clone(),
            soul: found.soul.text.clone(),
            instructions: found.instructions.text.clone(),
            notes: found.notes.iter().map(|n| n.text.text.clone()).collect(),
            about: found.about.iter().map(|a| a.text.clone()).collect(),
            confirmed: Vec::new(),
            originals: Vec::new(),
        };
        let marker = "marcador-de-prueba";
        let rejected = ImportedSkill {
            name: marker.into(),
            text: "sin cabecera".into(),
            ..ImportedSkill::default()
        };
        let skills = vec![found.private.skills[0].clone(), rejected];
        let Outcome::Created(done) = create(&socket, agent.clone(), skills).await.unwrap() else {
            panic!("sin crear")
        };
        assert_eq!(
            (done.notes, done.about, done.skills.len()),
            (agent.notes.len(), 1, 1)
        );
        assert_eq!(done.warnings.len(), 1);
        assert!(done.warnings[0].starts_with("Habilidad 2."));
        assert!(!done.warnings[0].contains(marker));
        // Una clave dudosa pide confirmación, y una segura no entra ni confirmada.
        let doubtful = |note: &str, confirmed: &[&str]| ImportedAgent {
            again: true,
            name: format!("{name} dos"),
            notes: vec![note.to_owned()],
            confirmed: confirmed.iter().map(|c| (*c).to_owned()).collect(),
            ..agent.clone()
        };
        let asked = create(&socket, doubtful("PIN: 4821", &[]), Vec::new()).await;
        assert!(matches!(asked, Ok(Outcome::Doubtful { pieces }) if pieces[0].piece == "note:0"));
        let sure = doubtful("contraseña: Gato4481", &["note:0"]);
        assert!(create(&socket, sure, Vec::new()).await.is_err());
        let twice = create(&socket, agent, Vec::new()).await.err().unwrap();
        assert!(twice.contains("Ya trajiste"), "{twice}");
        let again = read(&socket, &typed, Some(home.path().into()), Arc::default())
            .await
            .unwrap();
        assert_eq!(again.agents[0].earlier[0].name, name);
        assert!(again.agents[0].skills[0].checked.same);
        made.push((name, done.import_id));
    }
    for (name, import_id) in made {
        let undone = undo(&socket, import_id).await.unwrap();
        assert_eq!(undone.removed[0], name);
        assert_eq!(undone.removed.len(), 2);
        assert!(undone.kept.is_empty());
    }
}

#[test]
fn a_workspace_among_keys_or_chats_is_not_opened() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".openclaw");
    for path in ["~/.openclaw/../otro", "~/.openclaw-copia/workspace"] {
        assert_eq!(
            inside(path, &root, Some(home.path())),
            Err(Outside::Elsewhere)
        );
    }
    for place in [
        "credentials",
        "agents/main/sessions",
        "workspace/sessions",
        ".oculta",
        "auth",
        "keys",
        "whatsapp",
        "browser",
    ] {
        assert_eq!(
            inside(&format!("~/.openclaw/{place}"), &root, Some(home.path())),
            Err(Outside::Private),
            "{place}"
        );
        put(&root, &format!("{place}/SOUL.md"), "privado");
    }
    put(
        &root,
        "openclaw.json",
        r#"{"agents":{"$include":"x.json","entries":{"a":{"workspace":"~/.openclaw/credentials"},"b":{"workspace":"~/.openclaw/agents/main/sessions"}}}}"#,
    );
    put(&root, "workspace/SOUL.md", "Hola.");
    let reading = folder(&root, Some(home.path())).unwrap();
    assert_eq!(reading.agents.len(), 1);
    assert_eq!(reading.agents[0].soul.trim(), "Hola.");
    let remarks = reading.remarks.join("\n");
    assert!(remarks.contains("claves o de conversaciones") && remarks.contains("varios ficheros"));
}

#[test]
fn own_skills_are_not_hidden_by_the_bundled_ones() {
    let home = tempfile::tempdir().unwrap();
    let root = hermes(home.path());
    let text = "---\nname: x\ndescription: Algo.\n---\nPasos.\n";
    let mut manifest = String::new();
    for i in 0..80 {
        put(&root, &format!("skills/aaa/serie-{i}/SKILL.md"), text);
        manifest.push_str(&format!("serie-{i}:abc\n"));
    }
    put(&root, "skills/.bundled_manifest", &manifest);
    put(&root, "skills/otras/actas/SKILL.md", text);
    symlink(home.path(), root.join("skills/enlazada")).unwrap();
    let agent = &folder(&root, None).unwrap().agents[0];
    let names: Vec<_> = agent.skills.iter().map(|(s, _)| s.name.as_str()).collect();
    assert_eq!(names, ["actas", "actas"], "las dos, aunque se llamen igual");
    let told = |words: &str| agent.left.iter().any(|l| l.what.contains(words));
    assert!(
        told("80 habilidades de serie") && told("1 habilidad omitida") && !told("enlazada"),
        "{:?}",
        agent.left
    );

    // Sin la lista se cuentan las 82 habilidades menos las que caben.
    fs::remove_file(root.join("skills/.bundled_manifest")).unwrap();
    let agent = &folder(&root, None).unwrap().agents[0];
    assert_eq!(agent.skills.len(), MAX_SKILLS);
    assert!(
        agent
            .left
            .iter()
            .any(|l| l.what == "22 habilidades omitidas" && l.why.contains("No caben"))
    );
}

#[test]
fn a_cancelled_reading_gives_nothing() {
    let home = tempfile::tempdir().unwrap();
    let root = openclaw(home.path());
    let now = ReadingNow::default();
    let first = now.next();
    let second = now.next();
    assert!(first.load(Ordering::Relaxed) && !second.load(Ordering::Relaxed));
    assert_eq!(read_folder(&root, None, &first).err().unwrap(), CANCELLED);
    assert!(read_folder(&root, Some(home.path()), &second).is_ok());
}

#[test]
fn older_and_profile_folders_are_detected() {
    let home = tempfile::tempdir().unwrap();
    for name in [".clawdbot", ".openclaw-taller", ".openclawno"] {
        fs::create_dir(home.path().join(name)).unwrap();
    }
    put(home.path(), ".clawdbot/clawdbot.json", "{}");
    put(home.path(), ".clawdbot/workspace/SOUL.md", "Hola.");
    let names: Vec<String> = places(Some(home.path()), None)
        .iter()
        .filter(|p| p.found)
        .map(|p| p.path.rsplit('/').next().unwrap().to_owned())
        .collect();
    assert_eq!(names, [".clawdbot", ".openclaw-taller"]);
    let reading = folder(&home.path().join(".clawdbot"), Some(home.path())).unwrap();
    assert_eq!(reading.agents[0].soul.trim(), "Hola.");
}

#[test]
fn identity_preserves_technical_label_separators() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    for key in ["DB_PASSWORD", "DB__PASSWORD"] {
        for label in [
            format!("{key}:"),
            format!("**{key}:**"),
            format!("__{key}__:"),
            format!("__{key}:__"),
        ] {
            put(&root, "IDENTITY.md", &format!("- {label}\n- luna de papel"));
            let reading = folder(&root, Some(home.path())).unwrap();
            assert_eq!(
                reading.agents[0].soul.trim(),
                format!("- {key}:\n- luna de papel")
            );
        }
    }
}

#[test]
fn identity_keeps_the_label_before_a_separate_value() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    for text in [
        "Contraseña:\nluna de papel",
        "- **Contraseña:**\n\n- luna de papel",
    ] {
        put(&root, "IDENTITY.md", text);
        let reading = folder(&root, Some(home.path())).unwrap();
        let soul = &reading.agents[0].soul;
        assert!(soul.contains("Contraseña:") && soul.contains("luna de papel"));
    }
}

#[test]
fn private_diary_files_never_become_notes() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    put(&root, "SOUL.md", "Directa.");
    put(&root, "memory/2026-01-01.md", "Una nota.");
    for file in ["tokens.md", "credentials.md", "SECRETS.md"] {
        put(&root, &format!("memory/{file}"), "marcador privado");
    }
    let reading = folder(&root, Some(home.path())).unwrap();
    let agent = &reading.agents[0];
    assert_eq!(agent.notes.len(), 1);
    assert!(agent.notes[0].piece.text.contains("Una nota."));
    let left = serde_json::to_string(&agent.left).unwrap();
    assert!(left.contains("Diario: 3 entradas privadas"));
    assert!(!left.contains("tokens.md"));
}

#[test]
fn omitted_skills_never_expose_unchecked_names() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    put(&root, "SOUL.md", "Directa.");
    for i in 0..MAX_SKILLS {
        put(&root, &format!("skills/aaa-{i}/SKILL.md"), "Pasos.");
    }
    let marker = "marcador-privado-de-prueba";
    put(
        &root,
        &format!("skills/{marker}/SKILL.md"),
        &"x".repeat(SKILL + 1),
    );
    put(&root, &format!("skills/{marker}-vacia/otro"), "x");
    put(&root, &format!("skills/{marker}-min/skill.md"), "x");
    let reading = folder(&root, Some(home.path())).unwrap();
    let raw = &reading.agents[0];
    assert_eq!(raw.skills.len(), MAX_SKILLS);
    assert!(!serde_json::to_string(&raw.left).unwrap().contains(marker));
    assert!(raw.left.iter().any(|l| l.why.contains("No caben")));
}

#[test]
fn unreadable_skills_are_counted_without_exposing_their_names() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    let marker = "marcador-privado-de-prueba";
    put(&root, "SOUL.md", "Directa.");
    put(
        &root,
        &format!("skills/{marker}/SKILL.md"),
        &"x".repeat(65 * 1024),
    );
    let reading = folder(&root, Some(home.path())).unwrap();
    let raw = &reading.agents[0];
    assert!(raw.skills.is_empty());
    assert!(!serde_json::to_string(&raw.left).unwrap().contains(marker));
    assert!(raw.left.iter().any(|l| l.what == "1 habilidad omitida"));
}

#[test]
fn diary_locations_never_reuse_untrusted_filenames() {
    assert_eq!(diary_date("2024-02-29.md"), Some("2024-02-29"));
    assert_eq!(diary_date("2025-02-29.md"), None);
    assert_eq!(diary_date("2026-01-01-marcador.md"), None);
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("muestra");
    put(&root, "SOUL.md", "Directa.");
    put(&root, "memory/marcador.md", "Nota inventada.");
    put(&root, "memory/marcador-grande.md", &"x".repeat(MEMORY + 1));
    let reading = folder(&root, Some(home.path())).unwrap();
    let raw = &reading.agents[0];
    let note = &raw.notes[0];
    assert!(note.diary);
    assert_eq!(note.piece.text, "Nota inventada.");
    let checked = CheckedText {
        secrets: vec![1],
        ..CheckedText::default()
    };
    let preview = reviewed(checked, |line| format!("{}, línea {line}", note.file));
    let wire = serde_json::to_string(&(preview, &raw.left)).unwrap();
    assert!(wire.contains("Diario, entrada") && wire.contains("línea 1"));
    assert!(!wire.contains("marcador"));
}

#[test]
fn skipped_files_and_skill_counts_are_reported() {
    let home = tempfile::tempdir().unwrap();
    let root = openclaw(home.path());
    let work = root.join("workspace");
    put(&work, "memory/2025/01.md", "viejo");
    put(&work, "memory/apuntes.txt", "texto");
    symlink(home.path(), work.join("memory/2026-12-03.md")).unwrap();
    let text = "---\nname: x\ndescription: Algo.\n---\nPasos.\n";
    put(&work, "skills/minuscula/skill.md", text);
    put(&work, "skills/a/b/c/honda/SKILL.md", text);
    put(&work, "skills/vacia/leeme.txt", "x");
    put(&work, "skills/enorme/SKILL.md", &"x".repeat(SKILL + 1));
    let reading = folder(&root, Some(home.path())).unwrap();
    let left: String = reading.agents[0]
        .left
        .iter()
        .map(|l| format!("{} → {}\n", l.what, l.why))
        .collect();
    for (what, why) in [
        ("Diario: 1 entrada omitida", "subcarpetas"),
        ("Diario: 1 entrada omitida", "no se leen"),
        ("Diario: 1 entrada omitida", "enlaces"),
        ("1 habilidad omitida", "skill.md"),
        ("1 habilidad omitida", "hondas"),
        ("1 habilidad omitida", "ningún"),
        ("1 habilidad omitida", "pesa demasiado"),
    ] {
        assert!(
            left.lines().any(|l| l.contains(what) && l.contains(why)),
            "falta «{what}» en:\n{left}"
        );
    }

    let root = hermes(home.path());
    put(&root, "memories/otra.md", "x");
    symlink(home.path(), root.join("profiles/marcadorperfil")).unwrap();
    symlink(home.path(), root.join("memories/marcadormemoria")).unwrap();
    let reading = folder(&root, None).unwrap();
    let wire = serde_json::to_string(&(&reading.remarks, &reading.agents[0].left)).unwrap();
    assert!(wire.contains("1 perfil omitido") && wire.contains("Memoria: 1 entrada omitida"));
    assert!(wire.contains("Son enlaces") && !wire.contains("marcador"));
}

#[test]
fn a_folder_with_too_many_names_says_so() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("agente");
    put(&root, "SOUL.md", "Hola.");
    for i in 0..20_100 {
        fs::write(root.join(format!("zz{i}")), "").unwrap();
    }
    let reading = folder(&root, None).unwrap();
    let left = &reading.agents[0].left;
    assert!(
        left.iter().any(|l| l.why.contains("demasiados ficheros")),
        "{left:?}"
    );
}

#[test]
fn the_old_single_agent_setting_still_counts() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".openclaw");
    put(
        &root,
        "openclaw.json",
        r#"{"agent":{"workspace":"~/.openclaw/taller"}}"#,
    );
    put(&root, "taller/SOUL.md", "Hola.");
    let reading = folder(&root, Some(home.path())).unwrap();
    assert_eq!(reading.agents.len(), 1);
    assert_eq!(
        reading.agents[0].origin,
        origin_id("openclaw", &root.join("taller").to_string_lossy())
    );
}

#[test]
fn keys_are_located_without_showing_them() {
    let checked = CheckedText {
        text: "uno\ntres".into(),
        secrets: vec![2],
        doubts: vec![omabot_proto::agent_import::Doubt {
            line: 3,
            why: "podría ser un PIN".into(),
        }],
        ..CheckedText::default()
    };
    let shown = reviewed(checked, |line| format!("MEMORY.md, línea {}", line + 10));
    assert_eq!(shown.secret_at, ["MEMORY.md, línea 12"]);
    assert_eq!(shown.doubt, "MEMORY.md, línea 13: podría ser un PIN");
}
