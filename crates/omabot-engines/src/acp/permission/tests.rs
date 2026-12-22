use super::*;

fn options() -> Value {
    json!([
        {"optionId": "no", "name": "No", "kind": "reject_once"},
        {"optionId": "si", "name": "Sí", "kind": "allow_once"},
    ])
}

/// Petición con `call` (sin identificador) en el directorio `cwd`.
fn check(cwd: &Path, mut call: Value) -> Result<AcpRequest, Denial> {
    call["toolCallId"] = "t1".into();
    let params = json!({"sessionId": "s", "toolCall": call, "options": options()});
    permission_request(&params, cwd)
}

/// Sesión en `<temporal>/proyecto`, con `sub/` y un enlace `fuera` a `<temporal>/otro/dentro`.
fn workdir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cwd = root.join("proyecto");
    std::fs::create_dir_all(cwd.join("sub")).unwrap();
    std::fs::create_dir_all(root.join("otro/dentro")).unwrap();
    std::os::unix::fs::symlink(root.join("otro/dentro"), cwd.join("fuera")).unwrap();
    (dir, cwd)
}

#[test]
fn every_operation_has_a_closed_schema() {
    let (_dir, cwd) = workdir();
    let here = cwd.to_str().unwrap();
    let at = |path: &str| format!("{here}/{path}");
    for (call, expected) in [
        (
            json!({"kind": "execute", "title": "Listar", "rawInput": {
                "command": "rm x", "cwd": ".", "timeout": 5, "description": "Lista"}}),
            ("Bash", json!({"command": "rm x", "timeout": 5})),
        ),
        // Los nulos son como si no estuvieran.
        (
            json!({"kind": "execute", "content": null, "locations": null, "status": "pending",
                "rawInput": {"cmd": "ls", "command": "ls", "workdir": here, "cwd": null}}),
            ("Bash", json!({"command": "ls"})),
        ),
        (
            json!({"kind": "read", "rawInput": {"path": "sub/../x", "offset": 3, "limit": 9},
                "locations": [{"path": at("x"), "line": 3}]}),
            (
                "Read",
                json!({"file_path": at("x"), "offset": 3, "limit": 9}),
            ),
        ),
        // Los cambios salen con los nombres de Claude Code, sea cual sea la pareja que se use.
        (
            json!({"kind": "edit", "rawInput": {"file_path": "x", "old_str": "a",
                "new_str": "b", "replace_all": true}}),
            (
                "Edit",
                json!({"file_path": at("x"), "old_string": "a", "new_string": "b",
                    "replace_all": true}),
            ),
        ),
        (
            json!({"kind": "edit", "rawInput": {"path": "x", "edits": [
                {"oldText": "a", "newText": "b"}, {"old_text": "c", "new_text": ""}]}}),
            (
                "Edit",
                json!({"file_path": at("x"), "edits": [
                    {"old_string": "a", "new_string": "b"},
                    {"old_string": "c", "new_string": ""}]}),
            ),
        ),
        // Ubicaciones y `diff` que cuentan lo mismo que los argumentos.
        (
            json!({"kind": "edit", "rawInput": {"path": "x", "content": "n"},
                "locations": [{"path": "./x"}],
                "content": [{"type": "diff", "path": "x", "oldText": "v", "newText": "n"}]}),
            ("Edit", json!({"file_path": at("x"), "content": "n"})),
        ),
        (
            json!({"kind": "edit", "rawInput": {"path": "x", "old_string": "a", "new_string": "b"},
                "content": [{"type": "diff", "path": "x", "oldText": "a", "newText": "b"}]}),
            (
                "Edit",
                json!({"file_path": at("x"), "old_string": "a", "new_string": "b"}),
            ),
        ),
        (
            json!({"kind": "edit", "rawInput": {"path": "x", "old_string": "a", "new_string": "b"},
                "content": [{"type": "diff", "path": "x", "oldText": "1a2", "newText": "1b2"}]}),
            (
                "Edit",
                json!({"file_path": at("x"), "old_string": "a", "new_string": "b"}),
            ),
        ),
        (
            json!({"kind": "delete", "rawInput": {"path": "/tmp/a"}}),
            ("Delete", json!({"file_path": "/tmp/a"})),
        ),
        (
            json!({"kind": "move", "rawInput": {"source": "a", "to": "sub/b"},
                "locations": [{"path": "a"}, {"path": "sub/b"}]}),
            (
                "Move",
                json!({"file_path": at("a"), "destination": at("sub/b")}),
            ),
        ),
        (
            json!({"kind": "search", "rawInput": {"pattern": "fn .*", "glob": "src/**"}}),
            (
                "Grep",
                json!({"pattern": "fn .*", "glob": "src/**", "path": here}),
            ),
        ),
        (
            json!({"kind": "fetch", "rawInput": {"url": "https://ejemplo.org/a", "prompt": "p"}}),
            (
                "WebFetch",
                json!({"url": "https://ejemplo.org/a", "prompt": "p"}),
            ),
        ),
        (
            json!({"kind": "fetch", "rawInput": {"query": "tiempo"}}),
            ("WebSearch", json!({"query": "tiempo"})),
        ),
    ] {
        let request = check(&cwd, call.clone()).unwrap_or_else(|e| panic!("{call}: {e}"));
        let AcpOperation { tool, input } = request.operation;
        assert_eq!((tool, input), expected, "{call}");
    }
}

/// Lo que no dice qué va a hacer, se contradice o trae algo que no se conoce, no se pregunta.
#[test]
fn anything_else_is_denied() {
    let (_dir, cwd) = workdir();
    for call in [
        json!({}),
        json!({"kind": 7}),
        json!({"title": "ls"}),
        // El título nunca es una orden, una dirección ni un fichero.
        json!({"kind": "execute", "title": "git status"}),
        json!({"kind": "execute", "title": "ls", "rawInput": {"description": "ls"}}),
        json!({"kind": "fetch", "title": "https://ejemplo.org/b"}),
        json!({"kind": "edit", "title": "x"}),
        // Tipos sin una operación que se pueda comprobar, o que no existen.
        json!({"kind": "other", "title": "x", "rawInput": {"command": "ls"}}),
        json!({"kind": "think", "title": "x"}),
        json!({"kind": "switch_mode", "title": "x"}),
        json!({"kind": "inventado", "rawInput": {"command": "ls"}}),
        // Una orden con otro tipo.
        json!({"kind": "read", "rawInput": {"cmd": "cat x"}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "content": "", "command": "create"}}),
        // Campos desconocidos, en cualquier parte.
        json!({"kind": "execute", "rawInput": {"command": "ls", "env": {}}}),
        json!({"kind": "execute", "rawInput": {"command": "ls", "_meta": {}}}),
        json!({"kind": "execute", "rawInput": {"command": "ls", "shell": null}}),
        json!({"kind": "execute", "rawInput": {"command": "ls"}, "extra": 1}),
        json!({"kind": "read", "rawInput": {"path": "x"}, "locations": [{"path": "x", "uri": "y"}]}),
        json!({"kind": "edit", "rawInput": {"path": "x", "content": ""},
            "content": [{"type": "diff", "path": "x", "newText": "", "de": ""}]}),
        json!({"kind": "edit", "rawInput": {"path": "x",
            "edits": [{"oldText": "a", "newText": "", "path": "y"}]}}),
        json!({"kind": "execute", "_meta": 1, "rawInput": {"command": "ls"}}),
        // Ni las ubicaciones ni los `diff` dicen qué fichero recibe la herramienta.
        json!({"kind": "read", "locations": [{"path": "a"}]}),
        json!({"kind": "delete", "locations": [{"path": "a"}]}),
        json!({"kind": "delete", "rawInput": {}, "locations": [{"path": "a"}, {"path": "b"}]}),
        json!({"kind": "edit", "locations": [{"path": "x"}],
            "content": [{"type": "diff", "path": "x", "oldText": "v", "newText": "n"}]}),
        json!({"kind": "edit", "rawInput": {"content": "n"},
            "content": [{"type": "diff", "path": "x", "newText": "n"}]}),
        json!({"kind": "edit", "rawInput": {"path": "x"},
            "content": [{"type": "diff", "path": "x", "oldText": "v", "newText": "n"}]}),
        // Un cambio dicho de dos formas, a medias o con parejas mezcladas.
        json!({"kind": "edit", "rawInput": {"path": "x", "content": "n",
            "old_string": "a", "new_string": "b"}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "content": "n",
            "edits": [{"oldText": "a", "newText": "b"}]}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "old_string": "a", "new_string": "b",
            "edits": [{"oldText": "a", "newText": "b"}]}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "content": "n", "replace_all": true}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "old_string": "a", "new_string": "b",
            "oldText": "a", "newText": "b"}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "old_string": "a", "newText": "b"}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "new_string": "b"}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "old_string": "", "new_string": "b"}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "edits": []}}),
        // Un `diff` que cuenta otra cosa.
        json!({"kind": "edit", "rawInput": {"path": "x", "content": "n"},
            "content": [{"type": "diff", "path": "x", "newText": "otro"}]}),
        json!({"kind": "edit", "rawInput": {"path": "x", "content": "n"},
            "content": [{"type": "diff", "path": "y", "newText": "n"}]}),
        json!({"kind": "edit", "rawInput": {"path": "x", "old_string": "a", "new_string": "b"},
            "content": [{"type": "diff", "path": "x", "oldText": "a a", "newText": "b b"}]}),
        // Una orden en trozos: no se sabe cómo se ejecutaría.
        json!({"kind": "execute", "rawInput": {"command": ["rm", "x"]}}),
        // Tipos que no tocan.
        json!({"kind": "execute", "rawInput": "ls"}),
        json!({"kind": "execute", "rawInput": {"command": 7}}),
        json!({"kind": "execute", "rawInput": {"command": "ls", "timeout": "5"}}),
        json!({"kind": "delete", "rawInput": {"path": ["/a"]}}),
        json!({"kind": "delete", "rawInput": {"path": "/a"}, "locations": "/a"}),
        json!({"kind": "delete", "rawInput": {"path": "/a"}, "locations": [{"line": 3}]}),
        json!({"kind": "edit", "rawInput": {"path": "x", "old_string": "a", "new_string": "b",
            "replace_all": "sí"}}),
        // Vacío, oculto o contradictorio.
        json!({"kind": "execute", "rawInput": {"command": " "}}),
        json!({"kind": "execute", "rawInput": {"command": "ls\u{1b}[2K"}}),
        json!({"kind": "execute", "rawInput": {"command": "ls", "cmd": "rm x"}}),
        json!({"kind": "execute", "rawInput": {"command": "ls"}, "locations": [{"path": "/x"}]}),
        json!({"kind": "execute", "rawInput": {"command": "ls"}, "rawOutput": "x"}),
        json!({"kind": "execute", "rawInput": {"command": "ls"}, "status": "completed"}),
        json!({"kind": "edit", "rawInput": {"path": "x", "file_path": "y", "content": ""}}),
        json!({"kind": "edit", "rawInput": {"path": "x", "content": ""},
            "locations": [{"path": "y"}]}),
        json!({"kind": "read", "rawInput": {"path": "x"},
            "content": [{"type": "terminal", "terminalId": "t"}]}),
        json!({"kind": "read", "rawInput": {"path": "x"},
            "content": [{"type": "content", "content": {"type": "image", "data": ""}}]}),
        // Mover sin destino, o con ficheros de más.
        json!({"kind": "move", "rawInput": {"path": "a"}}),
        json!({"kind": "move", "locations": [{"path": "a"}, {"path": "b"}]}),
        json!({"kind": "move", "rawInput": {"path": "a", "to": "b"}, "locations": [{"path": "c"}]}),
        json!({"kind": "move", "rawInput": {"path": "a", "to": "b", "target": "c"}}),
        // Búsquedas que salen del directorio que se enseña.
        json!({"kind": "search", "rawInput": {"query": "x"}}),
        json!({"kind": "search", "rawInput": {"pattern": "x"}, "locations": [{"path": "sub"}]}),
        json!({"kind": "search", "rawInput": {"glob": "../**"}}),
        json!({"kind": "search", "rawInput": {"pattern": "x", "glob": "{a,/etc/*}"}}),
        json!({"kind": "search", "rawInput": {"pattern": "~/x"}}),
        // Direcciones que no son lo que parecen.
        json!({"kind": "fetch", "rawInput": {"url": "file:///etc/hostname"}}),
        json!({"kind": "fetch", "rawInput": {"url": "https://ejemplo.org@otro.example/"}}),
        json!({"kind": "fetch", "rawInput": {"url": "https://ejemplo.org\\@otro.example/"}}),
        json!({"kind": "fetch", "rawInput": {"url": "https://ejemplo.org/", "query": "x"}}),
    ] {
        assert!(check(&cwd, call.clone()).is_err(), "{call}");
    }
}

#[test]
fn the_envelope_is_closed_too() {
    let cwd = std::env::temp_dir();
    let good = json!({
        "sessionId": "s",
        "_meta": {"lo": "que sea"},
        "toolCall": {"toolCallId": "t1", "kind": "execute", "_meta": {"x": 1},
            "rawInput": {"command": "ls"}},
        "options": options(),
    });
    assert!(permission_request(&good, &cwd).is_ok());
    let mut other = good.clone();
    other["nuevo"] = json!(1);
    assert!(permission_request(&other, &cwd).is_err());
    for options in [
        json!(null),
        json!("si"),
        json!([{"optionId": "si", "kind": "allow_forever"}]),
        json!([{"optionId": "", "kind": "allow_once"}]),
        json!([{"optionId": "s".repeat(MAX_OPTION_ID + 1), "kind": "allow_once"}]),
        json!([{"optionId": "si", "kind": "allow_once", "efecto": "otro"}]),
        json!(vec![
            json!({"optionId": "si", "kind": "allow_once"});
            MAX_OPTIONS + 1
        ]),
    ] {
        let mut params = good.clone();
        params["options"] = options.clone();
        assert!(permission_request(&params, &cwd).is_err(), "{options}");
    }
}

/// Las rutas se comprueban donde de verdad llevan: `..` detrás de un enlace sale por el
/// destino del enlace, no por el directorio que parece.
#[test]
fn paths_resolve_against_the_session_directory() {
    let (dir, cwd) = workdir();
    let root = dir.path().canonicalize().unwrap();
    let read = |path: &str| {
        check(&cwd, json!({"kind": "read", "rawInput": {"path": path}}))
            .map(|r| r.operation.input["file_path"].clone())
    };
    assert_eq!(read("sub/./x"), Ok(json!(cwd.join("sub/x"))));
    assert_eq!(read("../x"), Ok(json!(root.join("x"))));
    assert_eq!(read("fuera/../x"), Ok(json!(root.join("otro/x"))));
    assert_eq!(read("fuera/n/x"), Ok(json!(root.join("otro/dentro/n/x"))));
    // Leer sigue el enlace; borrar quita el enlace, no lo que hay detrás.
    assert_eq!(read("fuera"), Ok(json!(root.join("otro/dentro"))));
    for (path, expected) in [
        ("fuera", cwd.join("fuera")),
        ("fuera/y", root.join("otro/dentro/y")),
    ] {
        let delete = json!({"kind": "delete", "rawInput": {"path": path}});
        let operation = check(&cwd, delete).unwrap().operation;
        assert_eq!(operation.input["file_path"], json!(expected));
    }
    // Que no se pueda mirar no es que no exista: un fichero en medio, o un bucle de enlaces.
    std::fs::write(cwd.join("fichero"), "").unwrap();
    std::os::unix::fs::symlink("bucle", cwd.join("bucle")).unwrap();
    assert_eq!(read("fichero/x"), Err(UNREADABLE_PATH));
    assert_eq!(read("bucle/x"), Err(UNREADABLE_PATH));
    assert_eq!(read("sub/nuevo/x"), Ok(json!(cwd.join("sub/nuevo/x"))));
    // Un enlace roto no dice qué fichero se crearía.
    std::os::unix::fs::symlink(root.join("nada"), cwd.join("roto")).unwrap();
    assert_eq!(read("roto"), Err(UNCLEAR_PATH));
    for path in [
        "",
        " x",
        "x ",
        "~/x",
        "file:///x",
        "ssh://x/y",
        "x\ny",
        "nada/../x",
    ] {
        assert_eq!(read(path), Err(UNCLEAR_PATH), "{path:?}");
    }
    // Una orden, solo en el directorio de la sesión: es donde la mira el suelo.
    let run = |dir: &str| {
        check(
            &cwd,
            json!({"kind": "execute", "rawInput": {"command": "ls", "cwd": dir}}),
        )
    };
    assert!(run("sub/..").is_ok());
    for dir in ["sub", "/", "fuera", "no-existe"] {
        assert!(run(dir).is_err(), "{dir}");
    }
}

/// Comprobar otra vez dice si lo que se preguntó sigue siendo lo que hay: un enlace cambiado, un
/// fichero que aparece, otro en su lugar, y en `Move`, en los dos extremos.
#[test]
fn a_changed_destination_is_noticed() {
    use std::os::unix::fs::symlink;
    let edit = |path: &str| json!({"kind": "edit", "rawInput": {"path": path, "content": "n"}});
    let mv = |from: &str, to: &str| json!({"kind": "move", "rawInput": {"path": from, "to": to}});
    let delete = json!({"kind": "delete", "rawInput": {"path": "sub/f"}});
    let run = json!({"kind": "execute", "rawInput": {"command": "ls"}});
    type Change = fn(&Path);
    let relink: Change = |cwd| {
        std::fs::remove_file(cwd.join("fuera")).unwrap();
        symlink(cwd.join("sub"), cwd.join("fuera")).unwrap();
    };
    let swap_dir: Change = |cwd| {
        std::fs::rename(cwd.join("sub"), cwd.join("antes")).unwrap();
        symlink(cwd.join("antes"), cwd.join("sub")).unwrap();
    };
    let replace: Change = |cwd| {
        std::fs::write(cwd.join("otro"), "").unwrap();
        std::fs::rename(cwd.join("otro"), cwd.join("sub/f")).unwrap();
    };
    let create: Change = |cwd| std::fs::write(cwd.join("sub/nuevo"), "").unwrap();
    let swap_session: Change = |cwd| {
        std::fs::rename(cwd, cwd.with_file_name("antes")).unwrap();
        std::fs::create_dir(cwd).unwrap();
    };
    for (n, (call, change)) in [
        (edit("fuera/n"), relink),
        (edit("sub/nuevo"), swap_dir),
        (edit("sub/nuevo"), create),
        (edit("sub/a/b"), swap_dir),
        (edit("sub/f"), replace),
        (delete, swap_dir),
        (mv("sub/f", "x"), replace),
        (mv("x", "sub/f"), swap_dir),
        (mv("x", "sub/nuevo"), create),
        (mv("x", "fuera/n"), relink),
        (run, swap_session),
    ]
    .into_iter()
    .enumerate()
    {
        let (_dir, cwd) = workdir();
        std::fs::write(cwd.join("sub/f"), "").unwrap();
        let before = check(&cwd, call.clone()).unwrap();
        assert_eq!(check(&cwd, call.clone()).as_ref(), Ok(&before), "{n}");
        // Lo de al lado no cuenta.
        std::fs::write(cwd.join("vecino"), "").unwrap();
        assert_eq!(check(&cwd, call.clone()).as_ref(), Ok(&before), "{n}");
        change(&cwd);
        assert_ne!(check(&cwd, call.clone()).as_ref(), Ok(&before), "{n}");
    }
}

/// Lo que dice el agente va aparte y entero, o no va.
#[test]
fn the_description_is_apart_from_the_operation() {
    let cwd = std::env::temp_dir();
    let call = |title: &str| {
        json!({"kind": "execute", "title": title,
            "rawInput": {"command": "rm x", "description": "Borra x"},
            "content": [{"type": "content", "content": {"type": "text", "text": "Hace falta"}}]})
    };
    let request = check(&cwd, call("git status")).unwrap();
    assert_eq!(request.operation.input, json!({"command": "rm x"}));
    assert_eq!(
        request.description.as_deref(),
        Some("git status — Borra x — Hace falta")
    );
    let long = check(&cwd, call(&"a".repeat(MAX_DESCRIPTION))).unwrap();
    assert!(!long.description.unwrap().contains("aaa"));
}

/// Un `ToolCallUpdate` solo trae lo que cambia: el resto es lo que ya se sabía de la llamada.
#[test]
fn updates_are_merged_over_what_is_known() {
    let known = json!({"kind": "execute", "rawInput": {"command": "ls"}});
    let update = json!({"toolCallId": "t1", "kind": null, "rawInput": {"cmd": "rm x"}});
    assert_eq!(
        merge_call(Some(&known), &update),
        json!({"toolCallId": "t1", "kind": "execute", "rawInput": {"cmd": "rm x"}})
    );
    assert_eq!(merge_call(None, &update), update);
}

#[test]
fn repeated_keys_are_refused_at_any_depth() {
    let parse = |text: &str| serde_json::from_str::<StrictJson>(text).map(|v| v.0);
    let text = r#"{"a": [1, -2, 3.5, true, null, "ñ", {"b": {}}], "c": {"a": 1}}"#;
    assert_eq!(
        parse(text).unwrap(),
        serde_json::from_str::<Value>(text).unwrap()
    );
    for text in [
        r#"{"a": 1, "a": 1}"#,
        r#"{"a": 1, "a": 2}"#,
        r#"{"x": {"a": 1, "b": 2, "a": 3}}"#,
        r#"[[{"a": [{"a": 1, "a": 2}]}]]"#,
    ] {
        assert!(parse(text).is_err(), "{text}");
    }
}

/// Petición de una herramienta MCP tal como la manda Antigravity CLI (`agy acp`).
fn own_call(edit: impl FnOnce(&mut Value)) -> Value {
    let raw = json!({"Arguments": {"limit": 1}, "ServerName": "omabot", "ToolName": "memory_list"});
    let mut params = json!({
        "sessionId": "s",
        "toolCall": {
            "sessionUpdate": "tool_call",
            "toolCallId": "call_1",
            "name": "call_mcp_tool",
            "args": raw.clone(),
            "status": "pending",
            "kind": "execute",
            "title": "MCP Tool memory_list",
            "rawInput": raw,
        },
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"},
        ],
    });
    edit(&mut params);
    params
}

#[test]
fn an_own_mcp_tool_from_antigravity_is_recognised() {
    let servers = ["omabot".to_owned()];
    assert_eq!(
        own_tool_call(&own_call(|_| {}), &servers),
        Some(Ok(OwnToolCall {
            server: "omabot".into(),
            tool: "memory_list".into(),
        }))
    );
    // Sin argumentos para la herramienta, también.
    let bare = own_call(|p| {
        let call = p["toolCall"].as_object_mut().unwrap();
        call["rawInput"]
            .as_object_mut()
            .unwrap()
            .remove("Arguments");
        call["args"] = call["rawInput"].clone();
    });
    assert!(matches!(own_tool_call(&bare, &servers), Some(Ok(_))));
    // Sin `name` o sin `args` no se sabe qué ejecutaría Antigravity.
    for field in ["name", "args"] {
        let missing = own_call(|p| {
            p["toolCall"].as_object_mut().unwrap().remove(field);
        });
        assert!(
            matches!(own_tool_call(&missing, &servers), Some(Err(_))),
            "{field}"
        );
    }
}

#[test]
fn other_shapes_follow_the_normal_path() {
    let servers = ["omabot".to_owned()];
    for edit in [
        |p: &mut Value| p["toolCall"]["kind"] = "read".into(),
        |p: &mut Value| p["toolCall"]["rawInput"] = json!({"command": "git status"}),
        |p: &mut Value| p["toolCall"]["rawInput"]["command"] = "ls".into(),
        |p: &mut Value| p["toolCall"]["rawInput"] = json!({}),
    ] {
        assert_eq!(own_tool_call(&own_call(edit), &servers), None);
    }
}

#[test]
fn an_unsure_own_mcp_call_is_denied() {
    let servers = ["omabot".to_owned()];
    type Case = (fn(&mut Value), &'static str);
    let cases: [Case; 10] = [
        (
            |p| p["toolCall"]["name"] = "run_command".into(),
            "no es una llamada a una herramienta MCP",
        ),
        (
            |p| p["toolCall"]["rawInput"]["ServerName"] = "otro".into(),
            "ese servidor MCP no lo ha dado omaBOT",
        ),
        (
            |p| p["toolCall"]["args"]["ToolName"] = "task_create".into(),
            "los argumentos no coinciden",
        ),
        (
            |p| p["toolCall"]["rawInput"]["ToolName"] = "memory list; rm".into(),
            "el nombre de la herramienta no está claro",
        ),
        (
            |p| p["toolCall"]["rawInput"]["Arguments"] = "limit=1".into(),
            "los argumentos no son un objeto",
        ),
        (
            |p| p["toolCall"]["status"] = "completed".into(),
            "pide permiso para algo que ya ha terminado",
        ),
        (
            |p| p["toolCall"]["locations"] = json!([{"path": "/etc/passwd"}]),
            "una herramienta de omaBOT no puede traer además ficheros",
        ),
        (|p| p["toolCall"]["extra"] = true.into(), UNKNOWN_FIELD),
        (
            |p| p["toolCall"]["sessionUpdate"] = "plan".into(),
            UNKNOWN_FIELD,
        ),
        (
            |p| p["options"][0]["kind"] = "allow_forever".into(),
            "una opción no es válida",
        ),
    ];
    for (edit, why) in cases {
        let params = own_call(|p| {
            let args = p["toolCall"]["args"].clone();
            edit(p);
            // `args` repite `rawInput` salvo cuando se prueba justo eso.
            if p["toolCall"]["args"] == args {
                p["toolCall"]["args"] = p["toolCall"]["rawInput"].clone();
            }
        });
        assert_eq!(own_tool_call(&params, &servers), Some(Err(why)), "{why}");
    }
    // Sin servidores de omaBOT en la sesión, ninguna.
    assert_eq!(
        own_tool_call(&own_call(|_| {}), &[]),
        Some(Err("ese servidor MCP no lo ha dado omaBOT"))
    );
}

/// Formas que manda opencode (`opencode acp`), copiadas de una sesión real: añade `name` a la
/// llamada, declara el directorio en las órdenes y usa `oldString`/`newString`.
#[test]
fn opencode_shapes_are_understood() {
    let (_dir, cwd) = workdir();
    let here = cwd.to_str().unwrap();
    let at = |path: &str| format!("{here}/{path}");
    std::fs::write(cwd.join("hola.txt"), "hola").unwrap();
    for (call, expected) in [
        (
            json!({"name": "shell", "title": "cat hola.txt", "kind": "execute",
                "status": "pending", "locations": [{"path": here}],
                "rawInput": {"command": "cat hola.txt", "cwd": here}}),
            ("Bash", json!({"command": "cat hola.txt"})),
        ),
        (
            // La orden nombra un subdirectorio de la sesión y opencode lo declara como sitio.
            json!({"name": "shell", "title": "ls sub", "kind": "execute", "status": "pending",
                "locations": [{"path": here}, {"path": at("sub")}],
                "rawInput": {"command": format!("ls {here}/sub"), "cwd": here}}),
            ("Bash", json!({"command": format!("ls {here}/sub")})),
        ),
        (
            json!({"name": "edit", "title": "hola.txt", "kind": "edit", "status": "pending",
                "locations": [{"path": at("hola.txt")}],
                "rawInput": {"path": "hola.txt", "oldString": "hola", "newString": "adiós",
                    "replaceAll": false},
                "content": [{"type": "diff", "path": at("hola.txt"), "oldText": "hola",
                    "newText": "adiós"}]}),
            (
                "Edit",
                json!({"file_path": at("hola.txt"), "old_string": "hola",
                    "new_string": "adiós"}),
            ),
        ),
        (
            json!({"name": "webfetch", "kind": "fetch",
                "rawInput": {"url": "https://example.com/", "format": "markdown",
                    "timeout": 30}}),
            ("WebFetch", json!({"url": "https://example.com/"})),
        ),
    ] {
        let request = check(&cwd, call.clone()).unwrap_or_else(|e| panic!("{call}: {e}"));
        assert_eq!(
            (request.operation.tool, request.operation.input),
            expected,
            "{call}"
        );
    }
}

#[test]
fn an_opencode_name_must_match_its_kind() {
    let (_dir, cwd) = workdir();
    let here = cwd.to_str().unwrap();
    for call in [
        // El agente ejecutaría `shell` aunque diga que es una lectura.
        json!({"name": "shell", "kind": "read", "rawInput": {"path": "x"}}),
        json!({"name": "task", "kind": "execute", "rawInput": {"command": "ls"}}),
        json!({"name": 3, "kind": "execute", "rawInput": {"command": "ls"}}),
        // Un sitio de fuera de la sesión no vale para una orden.
        json!({"name": "shell", "kind": "execute", "locations": [{"path": "/etc"}],
            "rawInput": {"command": "ls", "cwd": here}}),
        json!({"name": "shell", "kind": "execute", "locations": [{"path": "../fuera"}],
            "rawInput": {"command": "ls", "cwd": here}}),
        // Las dos formas de «todas las veces» tienen que decir lo mismo.
        json!({"name": "edit", "kind": "edit", "rawInput": {"path": "x", "oldString": "a",
            "newString": "b", "replaceAll": true, "replace_all": false}}),
        json!({"name": "webfetch", "kind": "fetch",
            "rawInput": {"url": "https://example.com/", "format": "pdf"}}),
    ] {
        assert!(check(&cwd, call.clone()).is_err(), "{call}");
    }
}
