use super::*;

fn grant(server: &str, tool: &str) -> McpToolRef {
    McpToolRef::new(server, tool).unwrap()
}

#[test]
fn hostile_names_never_become_configuration() {
    for (server, tool) in [
        ("notas", "lee\"={approval_mode=\"approve\"},\"escribe"),
        ("notas", "lee\nsandbox_mode=\"danger-full-access\""),
        ("notas", "lee\\u0022"),
        ("notas", "lee]"),
        ("notas", "lee*"),
        ("notas", "lée"),
        ("notas", "lee todo"),
        ("notas", ""),
        ("", "lee"),
        ("notas.tools", "lee"),
        ("notas\"", "lee"),
        ("notas\n", "lee"),
        ("notas]", "lee"),
    ] {
        assert_eq!(McpToolRef::new(server, tool), None, "{server:?} {tool:?}");
    }
    assert_eq!(McpToolRef::new("notas", &"a".repeat(129)), None);
}

#[test]
fn a_rule_name_has_a_single_reading() {
    // `a__b` + `c` y `a` + `b__c` se escribirían igual.
    assert_eq!(McpToolRef::new("a__b", "c"), None);
    assert_eq!(McpToolRef::new("a_", "b"), None);
    for (server, tool) in [("a", "b__c"), ("a", "_b"), ("a-b", "c.d"), ("_a", "b")] {
        let one = grant(server, tool);
        assert_eq!(McpToolRef::parse(&one.rule_name()), Some(one));
    }
    for name in [
        "mcp__a",
        "mcp__a__",
        "mcp____b",
        "a__b",
        "mcp__*__b",
        "Bash",
    ] {
        assert_eq!(McpToolRef::parse(name), None, "{name}");
    }
}

#[test]
fn overrides_name_each_tool_and_never_the_server() {
    assert!(overrides(&[]).is_empty());
    let o = overrides(&[
        grant("notas", "lee.todo"),
        grant("agenda", "lista"),
        grant("notas", "lista"),
        grant("notas", "lista"),
    ]);
    assert_eq!(
        o,
        [
            r#"mcp_servers.agenda.tools={"lista"={approval_mode="approve"}}"#,
            r#"mcp_servers.notas.tools={"lee.todo"={approval_mode="approve"},"lista"={approval_mode="approve"}}"#,
        ]
    );
    assert!(!o.iter().any(|o| o.contains("default_tools_approval_mode")));
}

#[test]
fn only_known_versions_are_supported() {
    for v in ["0.177.1", "0.178.0", "1.0.0"] {
        assert!(supported(Some(v)), "{v}");
    }
    for v in ["0.177.0", "0.99.9", "0.177.1-alpha.2", "0.178", "nueva"] {
        assert!(!supported(Some(v)), "{v}");
    }
    assert!(!supported(None));
    assert_eq!(
        version_of("omabot/0.177.1 (Linux) (omabot; 1)").as_deref(),
        Some("0.177.1")
    );
    assert_eq!(version_of("sin versión"), None);
    assert_eq!(version_of("omabot/\"; x"), None);
}

#[test]
fn what_is_remembered_expires_and_is_bounded() {
    let mut cache = Cache::default();
    let start = Instant::now();
    cache.put(1, Known::Accepted, start);
    let almost = start + CACHE_TTL - Duration::from_millis(1);
    assert!(cache.get(1, almost).is_some());
    assert!(cache.get(1, start + CACHE_TTL).is_none());
    assert!(cache.get(2, start).is_none());
    for key in 0..1000 {
        cache.put(key, Known::Catalog(None), start);
    }
    assert!(cache.0.len() <= MAX_CACHED);
}

#[test]
fn the_order_of_the_settings_does_not_matter() {
    let text = |json: &str| {
        let mut out = String::new();
        canonical(&serde_json::from_str(json).unwrap(), &mut out);
        out
    };
    assert_eq!(
        text(r#"{"a":1,"b":{"c":[1],"d":2}}"#),
        text(r#"{"b":{"d":2,"c":[1]},"a":1}"#)
    );
    assert_ne!(text(r#"{"a":[1,2]}"#), text(r#"{"a":[2,1]}"#));
    assert_ne!(text(r#"{"a":"1"}"#), text(r#"{"a":1}"#));
}

#[cfg(target_os = "linux")]
mod doble {
    use super::*;

    fn setup(env: &[(&str, &str)]) -> (tempfile::TempDir, CodexConfig, Turn) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("codex");
        crate::process::tests::write_script(
            &program,
            include_str!("../../tests/fixtures/codex-mcp-doble.sh"),
        );
        let turn = Turn {
            cwd: Some(dir.path().canonicalize().unwrap()),
            env: env
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
            ..Default::default()
        };
        let config = CodexConfig {
            program,
            ..Default::default()
        };
        (dir, config, turn)
    }

    fn offer(tool: &str, declares_read_only: bool) -> Result<McpOffer, McpRefusal> {
        Ok(McpOffer {
            tool: grant("notas", tool),
            declares_read_only,
        })
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[tokio::test]
    async fn codex_says_which_tools_can_be_granted() {
        let (dir, config, turn) = setup(&[]);
        let wanted = names(&[
            // Las reglas creadas desde una tarjeta van en minúsculas.
            "mcp__notas__lee.todo",
            "mcp__notas__lista",
            "mcp__notas__muda",
            "mcp__notas__titulada",
            "mcp__notas__borra",
            "mcp__notas__escribe",
            "mcp__notas__confusa",
            "mcp__notas__casi",
            "mcp__notas__noexiste",
            "mcp__apagado__lista",
            "mcp__otro__lista",
            "mcp__caido__lista",
            "mcp__doble__lista",
            "mcp__notas__*",
        ]);
        let check = check(&config, &turn, &wanted, false).await.unwrap();
        assert_eq!(check.version.as_deref(), Some("0.177.1"));
        assert_eq!(
            check.tools,
            [
                offer("Lee.todo", true),
                offer("lista", true),
                // No aclaran nada: se marcan.
                offer("muda", false),
                offer("titulada", false),
                Err(McpRefusal::Writes),
                Err(McpRefusal::Writes),
                Err(McpRefusal::Writes),
                Err(McpRefusal::Writes),
                Err(McpRefusal::NoTool),
                Err(McpRefusal::NoServer),
                Err(McpRefusal::NoServer),
                Err(McpRefusal::ServerDown),
                Err(McpRefusal::Name),
                Err(McpRefusal::Name),
            ]
        );
        // Solo se arrancan los servidores de las reglas, y nunca un hilo ni un turno.
        let sent = std::fs::read_to_string(dir.path().join("peticiones")).unwrap();
        assert_eq!(sent.matches("mcpServerStatus/list").count(), 2, "{sent}");
        assert!(!sent.contains("thread/start") && !sent.contains("turn/start"));
    }

    #[tokio::test]
    async fn a_version_without_the_setting_grants_nothing() {
        for (key, value, version) in [
            ("VERSION_DOBLE", "0.150.0", "0.150.0"),
            // Dice ser válida, pero no arranca con el ajuste.
            ("AJUSTE_DOBLE", "no", "0.177.1"),
        ] {
            let (dir, config, turn) = setup(&[(key, value)]);
            let check = check(&config, &turn, &names(&["mcp__notas__lista"]), false)
                .await
                .unwrap();
            assert_eq!(
                check.tools,
                [Err(McpRefusal::Unsupported(Some(version.into())))]
            );
            let starts = std::fs::read_to_string(dir.path().join("arranques")).unwrap();
            assert_eq!(
                starts.lines().count(),
                if key == "AJUSTE_DOBLE" { 2 } else { 1 }
            );
        }
    }

    /// Veces que se ha arrancado un servidor MCP.
    fn asked(dir: &tempfile::TempDir) -> usize {
        std::fs::read_to_string(dir.path().join("peticiones"))
            .unwrap()
            .matches("mcpServerStatus/list")
            .count()
    }

    #[tokio::test]
    async fn servers_are_asked_again_only_when_something_changes() {
        let (dir, config, mut turn) = setup(&[("OTRA", "1")]);
        let wanted = names(&["mcp__notas__lista"]);
        let ask = async |turn: &Turn, fresh| {
            let mut c = check(&config, turn, &wanted, fresh).await.unwrap();
            c.tools.remove(0)
        };
        let declare = |hints: &str| std::fs::write(dir.path().join("declara"), hints).unwrap();
        declare("");
        assert_eq!(ask(&turn, false).await, offer("lista", false));
        // Ni una variable del turno que el servidor no usa obliga a repetir.
        turn.env = vec![("OTRA".into(), "2".into())];
        assert_eq!(ask(&turn, false).await, offer("lista", false));
        assert_eq!(asked(&dir), 1);
        // La herramienta pasa a escribir. Con `fresh`, u otra configuración, se ve al momento.
        declare(r#""readOnlyHint":false"#);
        assert_eq!(ask(&turn, true).await, Err(McpRefusal::Writes));
        assert_eq!(ask(&turn, false).await, Err(McpRefusal::Writes));
        assert_eq!(asked(&dir), 2);
        declare("");
        std::fs::write(dir.path().join("ajustes"), "2").unwrap();
        assert_eq!(ask(&turn, false).await, offer("lista", false));
        // Otra versión de Codex.
        turn.env.push(("VERSION_DOBLE".into(), "0.178.0".into()));
        ask(&turn, false).await.unwrap();
        assert_eq!(asked(&dir), 4);
    }

    #[tokio::test]
    async fn a_read_only_declaration_is_never_taken_from_memory() {
        let (dir, config, turn) = setup(&[]);
        let wanted = names(&["mcp__notas__LISTA"]);
        let ask = async || {
            let mut c = check(&config, &turn, &wanted, false).await.unwrap();
            c.tools.remove(0)
        };
        assert_eq!(ask().await, offer("lista", true));
        assert_eq!(ask().await, offer("lista", true));
        assert_eq!(asked(&dir), 2);
        // Pasa a escribir entre dos mensajes, sin que cambie nada más.
        std::fs::write(dir.path().join("declara"), r#""readOnlyHint":false"#).unwrap();
        assert_eq!(ask().await, Err(McpRefusal::Writes));
    }

    #[tokio::test]
    async fn a_silent_server_does_not_take_the_others_down() {
        let (dir, config, turn) = setup(&[]);
        let wanted = names(&["mcp__notas__lista", "mcp__mudo__lee"]);
        for _ in 0..2 {
            let check = check(&config, &turn, &wanted, false).await.unwrap();
            assert_eq!(
                check.tools,
                [offer("lista", true), Err(McpRefusal::ServerDown)]
            );
        }
        // La segunda vez solo se repite el que declara que solo consulta: al mudo no se le espera.
        assert_eq!(asked(&dir), 3);
    }

    #[tokio::test]
    async fn the_servers_of_omabot_are_not_touched_by_rules() {
        let (_dir, config, mut turn) = setup(&[]);
        turn.mcp_servers = vec![crate::McpServer {
            name: "notas".into(),
            ..Default::default()
        }];
        let check = check(&config, &turn, &names(&["mcp__notas__lista"]), false)
            .await
            .unwrap();
        assert_eq!(check.tools, [Err(McpRefusal::NoServer)]);
    }

    #[tokio::test]
    async fn without_codex_there_is_no_answer() {
        let (dir, mut config, turn) = setup(&[]);
        config.program = dir.path().join("no-existe");
        assert!(
            check(&config, &turn, &names(&["mcp__notas__lista"]), false)
                .await
                .is_err()
        );
    }
}
