//! Qué permisos del motor se pueden dar desde el panel de la barra (#92), sin abrir la app.
//!
//! Es una lista de lo permitido: solo se puede permitir una petición cuya entrada entera se
//! enseña en la tarjeta y cuyo efecto se reconoce del todo. Las lecturas pasan además por el
//! catálogo de `automatic_permissions`, que resuelve enlaces y excluye lo sensible. Lo demás se
//! puede denegar, y lo que no se entiende o toca instrucciones, solo ver en la app.

use std::path::Path;

use omabot_proto::{ApprovalEffect, ApprovalExplain, ApprovalRisk, QuickAnswer};
use serde_json::Value;

use super::automatic_permissions::AutomaticAction;
use crate::floor::FloorCtx;
use crate::hub::approvals::{mentions_secrets, prose_forbidden};

/// `protected`: el suelo dice que cambia instrucciones, permisos o configuración.
pub(super) fn classify(
    tool: &str,
    input: &Value,
    explain: &ApprovalExplain,
    ctx: &FloorCtx,
    protected: bool,
) -> QuickAnswer {
    let merges = prose_forbidden(&explain.request).is_some_and(|why| why.starts_with("fusionar"));
    if explain.unclassified || protected || merges {
        return QuickAnswer::Open;
    }
    let decide = explain.risk < ApprovalRisk::High
        && shown_whole(tool, input, explain)
        && recognized(tool, input, explain, ctx);
    if decide {
        QuickAnswer::Decide
    } else {
        QuickAnswer::Deny
    }
}

/// El campo que enseña la tarjeta de cada herramienta que se puede permitir aquí.
fn main_field(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "Bash" => "command",
        "Read" => "file_path",
        "WebFetch" => "url",
        "WebSearch" => "query",
        _ => return None,
    })
}

/// ¿Está en la tarjeta todo lo que lleva la entrada, tal cual? Una clave de más (un plazo, un
/// patrón, quitar el aislamiento) basta para que no.
fn shown_whole(tool: &str, input: &Value, explain: &ApprovalExplain) -> bool {
    let (Some(main), Some(fields)) = (main_field(tool), input.as_object()) else {
        return false;
    };
    let is = |key: &str, shown: &str| {
        fields.get(key).and_then(Value::as_str).map(str::trim) == Some(shown) && !shown.is_empty()
    };
    let optional = |key: &str, shown: &Option<String>| {
        !fields.contains_key(key) || is(key, shown.as_deref().unwrap_or_default())
    };
    let odd = |text: &str| {
        text.chars()
            .any(|c| right_to_left(c) || c != ' ' && c.is_whitespace())
    };
    fields
        .keys()
        .all(|k| k == main || k == "description" || (tool == "WebFetch" && k == "prompt"))
        && is(main, &explain.request)
        && !odd(&explain.request)
        && optional("description", &explain.description)
        && optional("prompt", &explain.prompt)
        && !explain.prompt.as_deref().is_some_and(odd)
}

/// Letras y signos de escrituras de derecha a izquierda: reordenan lo que se lee.
fn right_to_left(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// Compilar, pasar pruebas o `curl` no están: hacen lo que digan ficheros que la tarjeta no
/// enseña (`package.json`, `.cargo/config.toml`, `~/.curlrc`), y los puede haber escrito el bot.
fn recognized(tool: &str, input: &Value, explain: &ApprovalExplain, ctx: &FloorCtx) -> bool {
    use ApprovalEffect::{Internet, Read};
    match (tool, explain.effect) {
        ("Read", Some(Read)) => plain_read(tool, input, ctx),
        ("WebFetch", Some(Internet)) => public_url(&explain.request),
        ("WebSearch", Some(Internet)) => true,
        ("Bash", Some(Read)) => plain_read(tool, input, ctx),
        _ => false,
    }
}

/// Una dirección `https` que el daemon también tendría por pública, escrita a las claras. No se
/// consulta el DNS: sería salir a la red antes de tener permiso.
fn public_url(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .unwrap_or_default();
    let last = host.rsplit('.').next().unwrap_or_default();
    super::web::parse_url(url).is_ok()
        && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        // Ni una IP, tampoco en otra base, ni los nombres habituales de una red de casa.
        && last.len() >= 2
        && last.bytes().all(|b| b.is_ascii_alphabetic())
        && !["localdomain", "lan", "home", "arpa"]
            .iter()
            .any(|name| last.eq_ignore_ascii_case(name))
}

/// Una lectura del catálogo cerrado, con todas sus rutas ya resueltas dentro del proyecto y sin
/// nombres que huelan a clave.
fn plain_read(tool: &str, input: &Value, ctx: &FloorCtx) -> bool {
    let Some(root) = ctx
        .task_worktree
        .as_ref()
        .or(ctx.cwd.as_ref())
        .and_then(|root| root.canonicalize().ok())
    else {
        return false;
    };
    let Some(action) = AutomaticAction::from_request(tool, input, ctx) else {
        return false;
    };
    action.targets().all(|(original, resolved)| {
        resolved.starts_with(&root) && !smells_of_secret(original) && !smells_of_secret(resolved)
    })
}

fn smells_of_secret(path: &Path) -> bool {
    const PARTS: &[&str] = &[
        "clave",
        "contrasen",
        "passw",
        "secret",
        "private",
        "privad",
        "wallet",
    ];
    // Sin separadores: «api-key», «api_key» y «id_ed25519» se escriben de muchas formas.
    const JOINED: &[&str] = &[
        "apikey",
        "idrsa",
        "iddsa",
        "idecdsa",
        "ided25519",
        "ided448",
        "idxmss",
    ];
    path.components().any(|c| {
        let name = c.as_os_str().to_string_lossy().to_lowercase();
        let joined: String = name.chars().filter(|c| c.is_alphanumeric()).collect();
        mentions_secrets(&name)
            || PARTS.iter().any(|part| name.contains(part))
            || JOINED.iter().any(|part| joined.contains(part))
            || name
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == "pin")
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    #[test]
    fn only_public_urls_written_plainly() {
        for ok in ["https://ejemplo.org", "https://a.ejemplo.org/x?y=1#z"] {
            assert!(public_url(ok), "{ok}");
        }
        for bad in [
            "http://ejemplo.org",
            "https://localhost/x",
            "https://router.local",
            "https://nas.LAN/",
            "https://127.0.0.1/",
            "https://2130706433/",
            "https://0x7f.1/",
            "https://192.168.1.1/",
            "https://[::1]/",
            "https://ana@ejemplo.org",
            "https://ejemplo.org:8443",
            "https://ejemplo.org\\@otro.org",
            "https://ejémplo.org",
            "https://ejemplo.org/a b",
            "file:///etc/passwd",
        ] {
            assert!(!public_url(bad), "{bad}");
        }
    }

    #[test]
    fn names_of_keys_are_not_confused_with_ordinary_ones() {
        for secret in [
            "docs/api-key.txt",
            "docs/apikey",
            "docs/API_KEY.md",
            "llaves/id_dsa",
            "llaves/id_rsa.pub",
            "llaves/id_ed25519_sk",
            "llaves/id_ecdsa",
            "wallet.dat",
            "pin.txt",
            "docs/mi-pin.txt",
            "docs/clave.txt",
        ] {
            assert!(smells_of_secret(Path::new(secret)), "{secret}");
        }
        for plain in [
            "src/pinia.ts",
            "src/opinion.md",
            "src/spinner.rs",
            "docs/pintura.txt",
            "docs/id_card.md",
            "docs/idea.md",
            "docs/api.md",
            "docs/teclado.md",
        ] {
            assert!(!smells_of_secret(Path::new(plain)), "{plain}");
        }
    }

    fn card(tool: &str, input: &Value, effect: ApprovalEffect) -> ApprovalExplain {
        let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
        // Lo más favorable que podría salir: nada más que la entrada frena el permiso.
        ApprovalExplain {
            tool: tool.into(),
            request: main_field(tool).and_then(text).unwrap_or_default(),
            description: text("description"),
            prompt: text("prompt"),
            effect: Some(effect),
            cwd: Some("/srv/proyecto".into()),
            ..Default::default()
        }
    }

    const EFFECTS: [ApprovalEffect; 6] = [
        ApprovalEffect::Read,
        ApprovalEffect::Execute,
        ApprovalEffect::Internet,
        ApprovalEffect::Project,
        ApprovalEffect::Outside,
        ApprovalEffect::Unknown,
    ];

    fn best(tool: &str, input: &Value, ctx: &FloorCtx) -> bool {
        EFFECTS.iter().any(|e| {
            classify(tool, input, &card(tool, input, *e), ctx, false) == QuickAnswer::Decide
        })
    }

    #[test]
    fn protected_merges_and_unknown_open_the_app_and_high_risk_is_only_denied() {
        let ctx = FloorCtx::default();
        let input = json!({"query": "tarifas"});
        let base = card("WebSearch", &input, ApprovalEffect::Internet);
        let quick =
            |e: &ApprovalExplain, protected| classify("WebSearch", &input, e, &ctx, protected);
        assert_eq!(quick(&base, false), QuickAnswer::Decide);
        assert_eq!(quick(&base, true), QuickAnswer::Open);
        let with = |change: fn(&mut ApprovalExplain)| {
            let mut e = base.clone();
            change(&mut e);
            quick(&e, false)
        };
        assert_eq!(with(|e| e.unclassified = true), QuickAnswer::Open);
        assert_eq!(
            with(|e| e.request = "gh pr merge 12".into()),
            QuickAnswer::Open
        );
        assert_eq!(with(|e| e.risk = ApprovalRisk::High), QuickAnswer::Deny);
        assert_eq!(
            with(|e| e.request = "tari…".into()),
            QuickAnswer::Deny,
            "lo enseñado no es lo pedido"
        );
    }

    #[test]
    fn what_runs_project_code_or_hidden_settings_is_only_denied() {
        for command in [
            "cargo test",
            "cargo check",
            "npm test",
            "npm run build",
            "scripts/check.sh",
            "curl -s https://ejemplo.org/x",
        ] {
            let input = json!({"command": command});
            assert!(!best("Bash", &input, &FloorCtx::default()), "{command}");
        }
    }

    #[test]
    fn a_prompt_is_allowed_only_if_the_card_has_it_whole() {
        let ctx = FloorCtx::default();
        let quick = |prompt: &str, shown: Option<&str>| {
            let input = json!({"url": "https://ejemplo.org", "prompt": prompt});
            let mut e = card("WebFetch", &input, ApprovalEffect::Internet);
            e.prompt = shown.map(str::to_owned);
            classify("WebFetch", &input, &e, &ctx, false)
        };
        assert_eq!(
            quick("Resume las tarifas", Some("Resume las tarifas")),
            QuickAnswer::Decide
        );
        for (prompt, shown) in [
            ("Resume las tarifas", None),
            ("Resume las tarifas", Some("Resume las…")),
            ("Resume\nlas tarifas", Some("Resume\nlas tarifas")),
            ("\u{5d0}\u{5d1}", Some("\u{5d0}\u{5d1}")),
        ] {
            assert_eq!(quick(prompt, shown), QuickAnswer::Deny, "{prompt}");
        }
    }

    fn value() -> impl Strategy<Value = Value> {
        prop_oneof![
            any::<bool>().prop_map(Value::from),
            any::<i32>().prop_map(Value::from),
            Just(Value::Null),
            "[ -~]{0,12}".prop_map(Value::from),
            prop::collection::vec("[a-z]{0,5}", 0..3).prop_map(|v| json!(v)),
        ]
    }

    proptest! {
        #[test]
        fn nothing_with_a_field_the_card_does_not_show_can_be_allowed(
            which in 0usize..4,
            key in prop_oneof![
                Just("dangerouslyDisableSandbox".to_owned()),
                Just("run_in_background".to_owned()),
                Just("timeout".to_owned()),
                Just("prompt".to_owned()),
                Just("pattern".to_owned()),
                Just("limit".to_owned()),
                Just("cmd".to_owned()),
                "[A-Za-z_-]{1,12}",
            ],
            extra in value(),
        ) {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("notas.txt");
            std::fs::write(&file, "x").unwrap();
            let ctx = FloorCtx { cwd: Some(dir.path().to_owned()), ..Default::default() };
            let (tool, mut input) = [
                ("Bash", json!({"command": format!("cat {}", file.display())})),
                ("Read", json!({"file_path": file})),
                ("WebFetch", json!({"url": "https://ejemplo.org/x"})),
                ("WebSearch", json!({"query": "tarifas"})),
            ].into_iter().nth(which).unwrap();
            prop_assert!(best(tool, &input, &ctx), "sin nada de más sí: {input}");
            let main = main_field(tool).unwrap();
            prop_assume!(key != main && key != "description");
            prop_assume!(tool != "WebFetch" || key != "prompt");
            input[&key] = extra;
            prop_assert!(!best(tool, &input, &ctx), "{tool} {input}");
        }

        #[test]
        fn whatever_can_be_allowed_is_all_on_the_card(
            tool in prop_oneof![
                Just("Bash".to_owned()), Just("Read".to_owned()), Just("Write".to_owned()),
                Just("Edit".to_owned()), Just("Grep".to_owned()), Just("WebFetch".to_owned()),
                Just("WebSearch".to_owned()), Just("mcp__x__Bash".to_owned()), "[A-Za-z_]{1,8}",
            ],
            fields in prop::collection::btree_map(
                prop_oneof![
                    Just("command".to_owned()), Just("file_path".to_owned()), Just("url".to_owned()),
                    Just("query".to_owned()), Just("prompt".to_owned()), Just("content".to_owned()), Just("description".to_owned()),
                    "[a-z_]{1,8}",
                ],
                prop_oneof![
                    value(), Just(json!("cargo test")), Just(json!("https://ejemplo.org")),
                    Just(json!("/etc/shadow")), Just(json!("curl -s https://ejemplo.org")),
                ],
                0..4,
            ),
        ) {
            let input = json!(fields);
            for effect in EFFECTS {
                let e = card(&tool, &input, effect);
                if classify(&tool, &input, &e, &FloorCtx::default(), false) != QuickAnswer::Decide {
                    continue;
                }
                let main = main_field(&tool).unwrap();
                for (key, value) in &fields {
                    let shown = if key == main { Some(&e.request) } else {
                        prop_assert!(key == "description" || (key == "prompt" && tool == "WebFetch"));
                        if key == "prompt" { e.prompt.as_ref() } else { e.description.as_ref() }
                    };
                    prop_assert_eq!(value.as_str(), shown.map(String::as_str));
                }
            }
        }
    }
}
