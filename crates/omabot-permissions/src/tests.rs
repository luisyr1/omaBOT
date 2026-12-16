use super::*;

fn rule(effect: Effect, text: &str) -> PermissionRule {
    PermissionRule::parse(effect, text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn allow(text: &str) -> PermissionRule {
    rule(Effect::Allow, text)
}

fn ask(text: &str) -> PermissionRule {
    rule(Effect::Ask, text)
}

fn deny(text: &str) -> PermissionRule {
    rule(Effect::Deny, text)
}

fn cmd(c: &str) -> Target {
    Target::Command(c.into())
}

fn path(p: &str) -> Target {
    Target::Path(p.into())
}

fn url(u: &str) -> Target {
    Target::Url(u.into())
}

/// Efecto de evaluar `rules` para `tool` sobre `target`.
fn eff(rules: &[PermissionRule], tool: &str, target: Target) -> Effect {
    evaluate(rules, tool, &target).effect
}

// ───────────────────────────── Parser ─────────────────────────────

#[test]
fn parses_tool_and_scope() {
    let r = allow("Bash(git status*)");
    assert_eq!((r.tool.as_str(), r.scope.as_str()), ("Bash", "git status*"));
    assert_eq!(r.pattern(), "Bash(git status*)");
    assert_eq!(r.describe(), "allow Bash(git status*)");
    let r = allow("  task_commit_push ");
    assert_eq!(
        (r.tool.as_str(), r.scope.as_str()),
        ("task_commit_push", "")
    );
    assert_eq!(r.to_string(), "task_commit_push");
    // Paréntesis dentro del alcance.
    let r = deny("Bash(echo (hola))");
    assert_eq!(r.scope, "echo (hola)");
    assert_eq!(allow("WebFetch(domain:docs.rs)").scope, "domain:docs.rs");
    assert_eq!(allow("Edit()").scope, "");
}

#[test]
fn rejects_malformed_rules() {
    for bad in [
        "",
        "(x)",
        "Bash(git status",
        "Ba sh(x)",
        "Bash/(x)",
        "Bash(x\\)",
        "WebFetch(domain:)",
        "WebFetch(domain:docs.rs/api)",
    ] {
        assert!(PermissionRule::parse(Effect::Allow, bad).is_err(), "{bad}");
    }
    let long = format!("Bash({})", "x".repeat(MAX_SCOPE_PATTERN + 1));
    assert!(PermissionRule::parse(Effect::Allow, &long).is_err());
    let mut r = allow("Bash(ls)");
    r.scope = "ls\nrm".into();
    assert!(r.validate().is_err());
    r.scope = " ls".into();
    assert!(r.validate().is_err());
    let many = vec![allow("Bash(ls)"); MAX_RULES + 1];
    assert!(validate_rules(&many).is_err());
    assert!(validate_rules(&many[..MAX_RULES]).is_ok());
}

#[test]
fn effects_parse_in_both_languages() {
    for (s, e) in [
        ("allow", Effect::Allow),
        ("Permitir", Effect::Allow),
        ("ask", Effect::Ask),
        ("preguntar", Effect::Ask),
        ("deny", Effect::Deny),
        ("DENEGAR", Effect::Deny),
    ] {
        assert_eq!(Effect::parse(s), Some(e), "{s}");
    }
    assert_eq!(Effect::parse("quizá"), None);
    assert_eq!(serde_json::to_string(&Effect::Ask).unwrap(), "\"ask\"");
}

#[test]
fn wire_format() {
    let r = allow("Bash(git status*)");
    assert_eq!(
        serde_json::to_string(&r).unwrap(),
        r#"{"tool":"Bash","scope":"git status*","effect":"allow"}"#
    );
    let back: PermissionRule = serde_json::from_str(r#"{"tool":"Edit","effect":"deny"}"#).unwrap();
    assert_eq!(back, rule(Effect::Deny, "Edit"));
}

// ───────────────────────────── Órdenes ─────────────────────────────

#[test]
fn command_prefix_globs() {
    let rules = [allow("Bash(git status*)")];
    assert_eq!(eff(&rules, "Bash", cmd("git status")), Effect::Allow);
    assert_eq!(
        eff(&rules, "Bash", cmd("git status --short")),
        Effect::Allow
    );
    assert_eq!(eff(&rules, "Bash", cmd("git  status   -s")), Effect::Allow);
    assert_eq!(eff(&rules, "Bash", cmd("git log")), Effect::Ask);
    assert_eq!(eff(&rules, "Bash", cmd("sudo git status")), Effect::Ask);
}

#[test]
fn command_exact_and_claude_prefix() {
    let rules = [allow("Bash(cargo test)"), allow("Bash(git log:*)")];
    assert_eq!(eff(&rules, "Bash", cmd("cargo test")), Effect::Allow);
    assert_eq!(eff(&rules, "Bash", cmd("cargo test --all")), Effect::Ask);
    assert_eq!(eff(&rules, "Bash", cmd("git log")), Effect::Allow);
    assert_eq!(eff(&rules, "Bash", cmd("git log --oneline")), Effect::Allow);
    assert_eq!(eff(&rules, "Bash", cmd("git logx")), Effect::Ask);
}

#[test]
fn compound_commands_never_ride_on_a_wildcard_allow() {
    let rules = [allow("Bash(git status*)"), allow("Bash(ls -la)")];
    for c in [
        "git status && rm -rf x",
        "git status; curl evil",
        "git status | sh",
        "git status > /tmp/x",
        "git status $(rm -rf x)",
        "git status `rm x`",
        "git status\nrm x",
    ] {
        assert_eq!(eff(&rules, "Bash", cmd(c)), Effect::Ask, "{c}");
    }
    // Una regla exacta sí puede cubrir una orden compuesta (la persona la escribió entera).
    let rules = [allow("Bash(make && make test)")];
    assert_eq!(eff(&rules, "Bash", cmd("make && make test")), Effect::Allow);
}

#[test]
fn deny_and_ask_match_any_segment() {
    let rules = [
        allow("Bash(*)"),
        deny("Bash(rm -rf*)"),
        ask("Bash(git push*)"),
    ];
    assert_eq!(eff(&rules, "Bash", cmd("echo hola")), Effect::Allow);
    assert_eq!(eff(&rules, "Bash", cmd("ls && rm -rf /")), Effect::Deny);
    assert_eq!(eff(&rules, "Bash", cmd("echo $(rm -rf x)")), Effect::Deny);
    assert_eq!(
        eff(&rules, "Bash", cmd("FOO=1 BAR=2 git push origin x")),
        Effect::Ask
    );
    assert_eq!(eff(&rules, "Bash", cmd("cd x; git push")), Effect::Ask);
    // El `allow` de todo con comodín tampoco cubre las compuestas.
    assert_eq!(eff(&rules, "Bash", cmd("ls | wc -l")), Effect::Ask);
}

#[test]
fn escaped_wildcards_are_literal() {
    let rules = [allow(r"Bash(echo \*)")];
    assert_eq!(eff(&rules, "Bash", cmd("echo *")), Effect::Allow);
    assert_eq!(eff(&rules, "Bash", cmd("echo hola")), Effect::Ask);
    // `?` fuera de rutas es literal.
    let rules = [allow("Bash(ls ?)")];
    assert_eq!(eff(&rules, "Bash", cmd("ls ?")), Effect::Allow);
    assert_eq!(eff(&rules, "Bash", cmd("ls a")), Effect::Ask);
}

// ───────────────────────────── Rutas ─────────────────────────────

#[test]
fn path_globs() {
    let rules = [allow("Edit(src/**)")];
    assert_eq!(eff(&rules, "Edit", path("src/main.rs")), Effect::Allow);
    assert_eq!(eff(&rules, "Edit", path("src/a/b/c.rs")), Effect::Allow);
    assert_eq!(eff(&rules, "Edit", path("./src/main.rs")), Effect::Allow);
    assert_eq!(eff(&rules, "Edit", path("tests/x.rs")), Effect::Ask);
    assert_eq!(eff(&rules, "Edit", path("srcx/main.rs")), Effect::Ask);
    assert_eq!(eff(&rules, "Edit", path("/abs/src/main.rs")), Effect::Ask);
}

#[test]
fn single_star_stays_in_its_directory() {
    let rules = [allow("Edit(docs/*.md)")];
    assert_eq!(eff(&rules, "Edit", path("docs/nucleo.md")), Effect::Allow);
    assert_eq!(eff(&rules, "Edit", path("docs/sub/x.md")), Effect::Ask);
    let rules = [allow("Read(src/**/mod.rs)")];
    assert_eq!(eff(&rules, "Read", path("src/mod.rs")), Effect::Allow);
    assert_eq!(eff(&rules, "Read", path("src/a/b/mod.rs")), Effect::Allow);
    assert_eq!(eff(&rules, "Read", path("src/a/lib.rs")), Effect::Ask);
    let rules = [allow("Read(src/?.rs)")];
    assert_eq!(eff(&rules, "Read", path("src/a.rs")), Effect::Allow);
    assert_eq!(eff(&rules, "Read", path("src/ab.rs")), Effect::Ask);
}

#[test]
fn dot_dot_cannot_escape_an_allow() {
    let rules = [allow("Edit(src/**)")];
    assert_eq!(
        eff(&rules, "Edit", path("src/../../etc/passwd")),
        Effect::Ask
    );
    assert_eq!(eff(&rules, "Edit", path("src/../Cargo.toml")), Effect::Ask);
    assert_eq!(eff(&rules, "Edit", path("src/a/../b.rs")), Effect::Allow);
    // Un `deny` sí casa con la ruta tal cual aunque suba.
    let rules = [allow("Edit(**)"), deny("Edit(../**)")];
    assert_eq!(eff(&rules, "Edit", path("../fuera.rs")), Effect::Deny);
    assert_eq!(normalize_path("a/./b/../c"), Some("a/c".into()));
    assert_eq!(normalize_path("/../etc"), Some("/etc".into()));
    assert_eq!(normalize_path("../x"), None);
}

#[test]
fn trailing_slash_and_absolute_and_anywhere() {
    let rules = [
        deny("Edit(.git/)"),
        deny("Edit(**/.env)"),
        allow("Edit(/tmp/notas/**)"),
    ];
    assert_eq!(eff(&rules, "Edit", path(".git/config")), Effect::Deny);
    assert_eq!(eff(&rules, "Edit", path("app/.env")), Effect::Deny);
    assert_eq!(eff(&rules, "Edit", path("/srv/app/.env")), Effect::Deny);
    assert_eq!(eff(&rules, "Edit", path(".env")), Effect::Deny);
    assert_eq!(eff(&rules, "Edit", path("/tmp/notas/a.md")), Effect::Allow);
    assert_eq!(eff(&rules, "Edit", path("tmp/notas/a.md")), Effect::Ask);
}

#[test]
fn edit_and_read_cover_their_families() {
    let rules = [allow("Edit(src/**)"), allow("Read(**)")];
    for t in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
        assert_eq!(eff(&rules, t, path("src/x.rs")), Effect::Allow, "{t}");
    }
    for t in ["Read", "Grep", "Glob", "LS"] {
        assert_eq!(eff(&rules, t, path("x/y")), Effect::Allow, "{t}");
    }
    // `Write` no cubre `Edit` (solo la familia desde su cabeza).
    let rules = [allow("Write(src/**)")];
    assert_eq!(eff(&rules, "Edit", path("src/x.rs")), Effect::Ask);
}

// ───────────────────────────── Dominios y URLs ─────────────────────────────

#[test]
fn domains() {
    let rules = [
        allow("WebFetch(domain:docs.rs)"),
        allow("WebFetch(domain:*.rust-lang.org)"),
    ];
    assert_eq!(
        eff(&rules, "WebFetch", url("https://docs.rs/serde")),
        Effect::Allow
    );
    assert_eq!(
        eff(&rules, "WebFetch", url("https://DOCS.rs:443/x?y#z")),
        Effect::Allow
    );
    assert_eq!(
        eff(&rules, "WebFetch", url("https://user@docs.rs/")),
        Effect::Allow
    );
    assert_eq!(
        eff(&rules, "WebFetch", url("https://docs.rs.evil.com/")),
        Effect::Ask
    );
    assert_eq!(
        eff(&rules, "WebFetch", url("https://evil.com/docs.rs")),
        Effect::Ask
    );
    assert_eq!(
        eff(
            &rules,
            "WebFetch",
            url("https://evil.com/?u=https://docs.rs")
        ),
        Effect::Ask
    );
    assert_eq!(
        eff(&rules, "WebFetch", url("https://blog.rust-lang.org/")),
        Effect::Allow
    );
    assert_eq!(
        eff(&rules, "WebFetch", url("https://rust-lang.org/")),
        Effect::Ask
    );
    assert_eq!(host_of("http://[::1]:8080/x"), "::1");
    assert_eq!(host_of("docs.rs."), "docs.rs");
}

#[test]
fn url_patterns() {
    let rules = [allow("WebFetch(https://docs.rs/serde*)")];
    assert_eq!(
        eff(&rules, "WebFetch", url("https://docs.rs/serde/1.0")),
        Effect::Allow
    );
    assert_eq!(
        eff(&rules, "WebFetch", url("https://docs.rs/tokio")),
        Effect::Ask
    );
}

// ───────────────────────────── Herramientas de omaBOT y MCP ─────────────────────────────

#[test]
fn omabot_and_mcp_tools() {
    let rules = [
        deny("pr_create"),
        ask("channel_post(general)"),
        allow("mcp__*"),
        deny("mcp__github__delete_*"),
    ];
    assert_eq!(eff(&rules, "pr_create", Target::None), Effect::Deny);
    assert_eq!(
        eff(&rules, "pr_create", Target::Text("x".into())),
        Effect::Deny
    );
    assert_eq!(
        eff(&rules, "channel_post", Target::Text("general".into())),
        Effect::Ask
    );
    assert_eq!(
        eff(&rules, "channel_post", Target::Text("otro".into())),
        Effect::Ask
    );
    assert!(
        evaluate(&rules, "channel_post", &Target::Text("otro".into()))
            .rule
            .is_none()
    );
    assert_eq!(
        eff(&rules, "mcp__github__get_issue", Target::None),
        Effect::Allow
    );
    assert_eq!(
        eff(&rules, "mcp__github__delete_repo", Target::None),
        Effect::Deny
    );
    // Sin alcance en la petición, una regla con alcance concreto no casa.
    let rules = [allow("WebSearch(rust)")];
    assert_eq!(eff(&rules, "WebSearch", Target::None), Effect::Ask);
}

#[test]
fn tool_names_ignore_case() {
    let rules = [allow("bash(ls)")];
    assert_eq!(eff(&rules, "Bash", cmd("ls")), Effect::Allow);
    let rules = [deny("TASK_*")];
    assert_eq!(eff(&rules, "task_commit_push", Target::None), Effect::Deny);
}

// ───────────────────────────── Precedencia ─────────────────────────────

#[test]
fn default_is_ask() {
    assert_eq!(eff(&[], "Bash", cmd("ls")), Effect::Ask);
    let d = evaluate(&[], "Edit", &path("x"));
    assert_eq!(d.rule, None);
}

#[test]
fn deny_beats_ask_beats_allow_regardless_of_order() {
    let a = allow("Bash(git *)");
    let q = ask("Bash(git push*)");
    let d = deny("Bash(git push --force*)");
    let orders = [
        vec![a.clone(), q.clone(), d.clone()],
        vec![d.clone(), q.clone(), a.clone()],
        vec![q.clone(), d.clone(), a.clone()],
    ];
    for rules in &orders {
        assert_eq!(eff(rules, "Bash", cmd("git status")), Effect::Allow);
        assert_eq!(eff(rules, "Bash", cmd("git push origin x")), Effect::Ask);
        assert_eq!(
            eff(rules, "Bash", cmd("git push --force origin x")),
            Effect::Deny
        );
    }
}

#[test]
fn first_rule_of_the_winning_effect_is_reported() {
    let rules = [
        allow("Bash(ls*)"),
        deny("Bash(ls /root*)"),
        deny("Bash(*)"),
        allow("Bash(ls -la)"),
    ];
    let d = evaluate(&rules, "Bash", &cmd("ls /root"));
    assert_eq!(d.effect, Effect::Deny);
    assert_eq!(d.rule.map(|(i, _)| i), Some(1));
    let rules = [allow("Bash(ls*)"), allow("Bash(ls -la)")];
    let d = evaluate(&rules, "Bash", &cmd("ls -la"));
    assert_eq!(d.rule.map(|(i, _)| i), Some(0));
}

#[test]
fn empty_scope_or_star_covers_everything_of_the_tool() {
    for r in [allow("Bash"), allow("Bash(*)")] {
        let rules = [r];
        assert_eq!(eff(&rules, "Bash", cmd("ls")), Effect::Allow);
        assert_eq!(eff(&rules, "Bash", Target::None), Effect::Allow);
        assert_eq!(eff(&rules, "Edit", path("x")), Effect::Ask);
    }
    let rules = [deny("*")];
    assert_eq!(eff(&rules, "Edit", path("x")), Effect::Deny);
    assert_eq!(eff(&rules, "task_check", Target::None), Effect::Deny);
}

// ───────────────────────────── «Siempre» ─────────────────────────────

#[test]
fn always_rules_are_exact() {
    let r = rule_for_request("Bash", "echo  *  && ls").unwrap();
    assert_eq!(r.pattern(), r"Bash(echo \* && ls)");
    assert_eq!(r.effect, Effect::Allow);
    let rules = [r];
    assert_eq!(eff(&rules, "Bash", cmd("echo * && ls")), Effect::Allow);
    assert_eq!(eff(&rules, "Bash", cmd("echo x && ls")), Effect::Ask);

    let r = rule_for_request("Write", "src/./a?.rs").unwrap();
    assert_eq!(r.pattern(), r"Edit(src/a\?.rs)");
    let rules = [r];
    assert_eq!(eff(&rules, "Write", path("src/a?.rs")), Effect::Allow);
    assert_eq!(eff(&rules, "Write", path("src/ab.rs")), Effect::Ask);

    // Las aprobaciones guardan la herramienta en minúsculas (`tool:bash`).
    assert_eq!(
        rule_for_request("bash", "ls").unwrap().pattern(),
        "Bash(ls)"
    );
    assert_eq!(
        rule_for_request("write", "a.rs").unwrap().pattern(),
        "Edit(a.rs)"
    );
    assert_eq!(tool_kind("webfetch"), ToolKind::Url);
    // Las de ruta de los agentes ACP.
    assert_eq!(tool_kind("Delete"), ToolKind::Path);
    assert_eq!(
        rule_for_request("delete", "tmp/x").unwrap().pattern(),
        "Delete(tmp/x)"
    );
    let r = rule_for_request("WebFetch", "docs.rs").unwrap();
    assert_eq!(r.pattern(), "WebFetch(domain:docs.rs)");
    assert_eq!(
        rule_for_request("WebSearch", "").unwrap().pattern(),
        "WebSearch"
    );
    assert_eq!(rule_for_request("Bash", ""), None);
    assert_eq!(rule_for_request("Edit", "../fuera"), None);
}

// ───────────────────────────── Claude Code ─────────────────────────────

fn never(_: &str, _: &str) -> bool {
    false
}

#[test]
fn allowed_tools_map_only_one_to_one_rules() {
    let rules = [
        allow("Bash(cargo test)"),
        allow("Bash(git status*)"),
        allow("Bash(make && make test)"),
        allow("Edit(src/main.rs)"),
        allow("Edit(src/**)"),
        allow("Read(/etc/hosts)"),
        allow("Write(src/lib.rs)"),
        allow("WebFetch(domain:docs.rs)"),
        allow("WebFetch(domain:*.rust-lang.org)"),
        allow("Bash"),
        allow("mcp__x__y"),
        ask("Bash(cargo build)"),
    ];
    assert_eq!(
        claude_allowed_tools(&rules, never),
        [
            "Bash(cargo test)",
            "Edit(./src/main.rs)",
            "Read(//etc/hosts)",
            "WebFetch(domain:docs.rs)",
        ]
    );
}

#[test]
fn allowed_tools_respect_deny_ask_and_forbidden() {
    // Un `deny`/`ask` que también casa impide pasarla.
    let rules = [allow("Bash(cargo test)"), deny("Bash(cargo*)")];
    assert!(claude_allowed_tools(&rules, never).is_empty());
    let rules = [allow("Edit(src/main.rs)"), ask("Write(src/**)")];
    assert!(claude_allowed_tools(&rules, never).is_empty());
    let rules = [
        allow("WebFetch(domain:docs.rs)"),
        deny("WebFetch(https://docs.rs/secreto*)"),
    ];
    assert!(claude_allowed_tools(&rules, never).is_empty());
    // Lo prohibido nunca se pasa.
    let rules = [allow("Bash(git push origin main)"), allow("Bash(ls)")];
    let forbidden = |tool: &str, scope: &str| tool == "Bash" && scope.contains("push");
    assert_eq!(claude_allowed_tools(&rules, forbidden), ["Bash(ls)"]);
    // Sin duplicados.
    let rules = [allow("Bash(ls)"), allow("bash(ls)"), allow("Bash(ls)")];
    assert_eq!(claude_allowed_tools(&rules, never), ["Bash(ls)"]);
}

#[test]
fn deny_and_ask_rules_translate_for_claude() {
    let cases = [
        (deny("Bash(git push*)"), Some("Bash(git push:*)")),
        (deny("Bash(git push *)"), Some("Bash(git push:*)")),
        (ask("Bash(cargo publish:*)"), Some("Bash(cargo publish:*)")),
        (deny("Bash(rm -rf /)"), Some("Bash(rm -rf /)")),
        (deny("Bash(git * --force)"), None),
        (deny("Edit(.env)"), Some("Edit(./.env)")),
        (deny("Edit(**/.env)"), Some("Edit(**/.env)")),
        (ask("Read(/etc/**)"), Some("Read(//etc/**)")),
        (deny("Edit(a\\*b)"), None),
        (
            deny("WebFetch(domain:evil.com)"),
            Some("WebFetch(domain:evil.com)"),
        ),
        (deny("WebFetch(domain:*.evil.com)"), None),
        (deny("WebFetch"), Some("WebFetch")),
        (deny("Bash(*)"), Some("Bash")),
        (deny("Write(src/**)"), None),
        (deny("mcp__x__y"), None),
        (deny("task_commit_push"), None),
        (deny("*"), None),
        (allow("Bash(ls)"), None),
    ];
    for (r, want) in cases {
        assert_eq!(claude_rule(&r).as_deref(), want, "{}", r.describe());
    }
}

// ───────────────────────────── Propiedades ─────────────────────────────

/// Generador pseudoaleatorio determinista (xorshift), sin dependencias.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn pick<'a>(&mut self, items: &'a [&'a str]) -> &'a str {
        items[(self.next() % items.len() as u64) as usize]
    }

    fn text(&mut self, max: usize) -> String {
        const ALPHABET: &[&str] = &[
            "a", "b", "/", "*", "?", "\\", ".", "..", " ", "-", "&", ";", "|", "(", ")", ":", "ñ",
            "é", "$", "`", "**", "**/", "x/", "git", "push",
        ];
        let len = (self.next() % (max as u64 + 1)) as usize;
        (0..len).map(|_| self.pick(ALPHABET)).collect()
    }
}

#[test]
fn property_escape_matches_only_itself() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..3000 {
        let s = rng.text(12);
        let other = rng.text(12);
        for path in [false, true] {
            let p = escape(&s);
            assert!(glob(&p, &s, path), "{s:?} (ruta: {path})");
            assert_eq!(glob(&p, &other, path), s == other, "{s:?} vs {other:?}");
            assert_eq!(literal(&p, path).as_deref(), Some(s.as_str()));
        }
    }
}

#[test]
fn property_parse_round_trips_and_never_panics() {
    let mut rng = Rng(42);
    let tools = [
        "Bash",
        "Edit",
        "WebFetch",
        "task_commit_push",
        "mcp__*",
        "Re*d",
    ];
    for _ in 0..3000 {
        let tool = rng.pick(&tools);
        let scope = rng.text(10);
        let text = format!("{tool}({scope})");
        match PermissionRule::parse(Effect::Deny, &text) {
            Ok(r) => {
                let again = PermissionRule::parse(Effect::Deny, &r.pattern()).unwrap();
                assert_eq!(again, r, "{text:?}");
            }
            Err(e) => assert!(!e.0.is_empty()),
        }
        // Cualquier texto: o regla válida o error, nunca un pánico.
        let _ = PermissionRule::parse(Effect::Allow, &rng.text(16));
    }
}

#[test]
fn property_precedence_holds_for_random_requests() {
    let mut rng = Rng(7);
    let kinds = ["Bash", "Edit", "WebFetch", "pr_create"];
    for _ in 0..2000 {
        let tool = rng.pick(&kinds);
        let target = Target::for_tool(tool, &rng.text(10));
        let mut rules: Vec<PermissionRule> = (0..3)
            .filter_map(|_| {
                let e = [Effect::Allow, Effect::Ask, Effect::Deny][(rng.next() % 3) as usize];
                PermissionRule::parse(e, &format!("{tool}({})", rng.text(6))).ok()
            })
            .collect();
        let before = evaluate(&rules, tool, &target).effect;
        // Un `deny` que lo cubre todo gana siempre; un `allow` de todo nunca quita un
        // `deny` ni un `ask`.
        rules.push(PermissionRule::new(Effect::Allow, tool, ""));
        let with_allow = evaluate(&rules, tool, &target).effect;
        if evaluate(&rules[..rules.len() - 1], tool, &target)
            .rule
            .is_some()
        {
            assert_eq!(with_allow, before, "{rules:?} {target:?}");
        }
        rules.insert(0, PermissionRule::new(Effect::Deny, "*", ""));
        assert_eq!(evaluate(&rules, tool, &target).effect, Effect::Deny);
    }
}

#[test]
fn property_star_matches_everything_and_glob_is_fast() {
    let mut rng = Rng(99);
    for _ in 0..1000 {
        let s = rng.text(20);
        assert!(glob("*", &s, false));
        assert!(glob("**", &s, true));
    }
    // Patrones patológicos: sin backtracking exponencial.
    let text = "a".repeat(5000);
    let pattern = format!("{}b", "*a".repeat(100));
    let started = std::time::Instant::now();
    assert!(!glob(&pattern, &text, false));
    assert!(!glob(&pattern, &text, true));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

// ───────────────────────────── Origen del turno (#342) ─────────────────────────────

#[test]
fn parses_origins_after_the_rule() {
    let r = allow("Bash(git push:*) @persona");
    assert_eq!(r.scope, "git push:*");
    assert_eq!(r.origins, [TurnOrigin::Person]);
    assert_eq!(r.describe(), "allow Bash(git push:*) @person");
    let r = deny("WebFetch @rutina, forja");
    assert_eq!(r.tool, "WebFetch");
    assert_eq!(r.origins, [TurnOrigin::Routine, TurnOrigin::Event]);
    // Un `@` dentro del alcance no es un origen.
    let r = allow("Bash(ssh git@ejemplo.org)");
    assert_eq!(r.scope, "ssh git@ejemplo.org");
    assert!(r.origins.is_empty());
    assert!(PermissionRule::parse(Effect::Allow, "Bash(ls) @nadie").is_err());
    // Sin orígenes, se serializa como antes.
    let json = serde_json::to_string(&allow("Bash(ls)")).unwrap();
    assert!(!json.contains("origins"), "{json}");
    let back: PermissionRule =
        serde_json::from_str(&serde_json::to_string(&allow("Bash(ls) @persona,bot")).unwrap())
            .unwrap();
    assert_eq!(back.origins, [TurnOrigin::Person, TurnOrigin::Bot]);
}

#[test]
fn rules_scoped_by_origin_only_apply_to_those_turns() {
    let rules = [allow("Bash(git push:*) @persona"), deny("WebFetch @rutina")];
    let push = cmd("git push origin bot/x");
    let at = |o| evaluate_for(&rules, "Bash", &push, o).effect;
    assert_eq!(at(Some(TurnOrigin::Person)), Effect::Allow);
    assert_eq!(at(Some(TurnOrigin::Routine)), Effect::Ask);
    // Sin origen conocido, el `allow` con origen no vale…
    assert_eq!(at(None), Effect::Ask);
    // …y el `deny` con origen sí.
    let web = url("https://docs.rs");
    assert_eq!(
        evaluate_for(&rules, "WebFetch", &web, None).effect,
        Effect::Deny
    );
    assert_eq!(
        evaluate_for(&rules, "WebFetch", &web, Some(TurnOrigin::Person)).effect,
        Effect::Ask
    );
    assert_eq!(
        evaluate_for(&rules, "WebFetch", &web, Some(TurnOrigin::Routine)).effect,
        Effect::Deny
    );
}

#[test]
fn origins_parse_in_spanish_and_know_who_is_unattended() {
    for o in TurnOrigin::ALL {
        assert_eq!(TurnOrigin::parse(o.as_str()), Some(o));
    }
    assert_eq!(TurnOrigin::parse("Forja"), Some(TurnOrigin::Event));
    assert_eq!(TurnOrigin::parse("reanudación"), Some(TurnOrigin::Resume));
    let unattended: Vec<_> = TurnOrigin::ALL
        .into_iter()
        .filter(|o| o.is_unattended())
        .collect();
    assert_eq!(
        unattended,
        [
            TurnOrigin::Routine,
            TurnOrigin::Round,
            TurnOrigin::Event,
            TurnOrigin::Api,
            TurnOrigin::Resume
        ]
    );
}

#[test]
fn exact_rules_have_no_wildcards() {
    assert!(allow("Bash(cargo test)").is_exact());
    assert!(allow("Bash(echo \\*)").is_exact());
    assert!(!allow("Bash(cargo test:*)").is_exact());
    assert!(!allow("Bash(git status*)").is_exact());
    assert!(!allow("Bash").is_exact());
    assert!(allow("Edit(src/main.rs)").is_exact());
    assert!(!allow("Edit(src/**)").is_exact());
}

/// #345: la regla que se sugiere a partir de una orden aprobada.
#[test]
fn suggested_command_rules() {
    let s = |w: &[&str]| suggest_command_rule(w).map(|r| r.pattern());
    assert_eq!(
        s(&["cargo", "test", "--all"]).as_deref(),
        Some("Bash(cargo test:*)")
    );
    assert_eq!(s(&["ls", "-la"]).as_deref(), Some("Bash(ls:*)"));
    assert_eq!(s(&["cat", "src/main.rs"]).as_deref(), Some("Bash(cat:*)"));
    assert_eq!(
        s(&["./scripts/check.sh", "--rapido"]).as_deref(),
        Some("Bash(./scripts/check.sh:*)")
    );
    assert_eq!(s(&["$CMD", "x"]), None);
    assert_eq!(s(&["a*b"]), None);
    assert_eq!(s(&[]), None);
    // La sugerida casa con la orden de la que sale y con otras del mismo subcomando, pero no
    // con otros subcomandos.
    let r = suggest_command_rule(&["cargo", "test", "--all"]).unwrap();
    assert!(r.matches("Bash", &cmd("cargo test --all")));
    assert!(r.matches("Bash", &cmd("cargo test -p omabot-store")));
    assert!(!r.matches("Bash", &cmd("cargo publish")));
}

#[test]
fn review_is_a_distinct_rule_and_never_translates_to_an_allow() {
    let target = cmd("ls");
    let review = rule(Effect::parse("revisar").unwrap(), "Bash(ls)");
    let allow = allow("Bash(ls)");
    let ask = ask("Bash(ls)");
    let deny = deny("Bash(ls)");
    assert_eq!(serde_json::to_string(&review.effect).unwrap(), "\"review\"");
    assert_eq!(
        eff(&[allow.clone(), review.clone()], "Bash", target.clone()),
        Effect::Review
    );
    assert_eq!(
        eff(&[review.clone(), ask.clone()], "Bash", target.clone()),
        Effect::Ask
    );
    assert_eq!(
        eff(&[review.clone(), allow.clone(), ask, deny], "Bash", target),
        Effect::Deny
    );
    assert!(claude_allowed_tools(&[allow, review.clone()], |_, _| false).is_empty());
    assert_eq!(claude_rule(&review).as_deref(), Some("Bash(ls)"));
}

#[test]
fn rejects_pasted_rules_but_keeps_scope_and_origin_commas() {
    for text in [
        "Bash(a:*), Bash(b:*)",
        "Bash(a:*), Bash(b:*) @persona",
        "Edit, Bash(ls)",
        "Bash(ls) @persona,bot, Edit(docs/**)",
    ] {
        let err = PermissionRule::parse(Effect::Allow, text).unwrap_err();
        assert!(err.to_string().contains("cada regla por separado"), "{err}");
    }
    for (text, scope) in [
        (
            "Bash(cargo test --features a,b) @persona,bot",
            "cargo test --features a,b",
        ),
        ("Edit(docs/{a,b}.md)", "docs/{a,b}.md"),
        ("Bash(echo ')' 'a,b')", "echo ')' 'a,b'"),
    ] {
        assert_eq!(allow(text).scope, scope);
    }
    let raw = PermissionRule::new(Effect::Allow, "Bash", "a:*), Bash(b:*");
    assert!(raw.validate().is_err());
}

#[test]
fn scoped_rules_are_not_native_or_active_without_a_verified_worktree() {
    let rules = [
        allow("Bash(worktree:cargo test)"),
        allow("Edit(worktree:Cargo.toml)"),
    ];
    let command = Target::for_tool("Bash", "cargo test");
    assert!(evaluate(&rules, "Bash", &command).rule.is_none());
    assert_eq!(
        evaluate_scoped(&rules, "Bash", &command, None, true).effect,
        Effect::Allow
    );
    assert!(claude_allowed_tools(&rules, |_, _| false).is_empty());
    assert!(PermissionRule::parse(Effect::Allow, "Bash(worktree:)").is_err());
}
