//! Catálogo positivo para explicar órdenes sin ejecutarlas. Una variante no cubierta no
//! hereda la clasificación de otra variante del mismo programa.
use std::path::Path;
use std::sync::LazyLock;

use omabot_proto::{ApprovalEffect, ApprovalRisk};
use regex::Regex;

use super::Word;

pub(super) struct Intent {
    pub phrase: String,
    pub effect: ApprovalEffect,
    pub risk: ApprovalRisk,
}

use ApprovalEffect::{Execute, Internet, Outside, Project, Read, Unknown};
use ApprovalRisk::{High, Low, Medium};

/// Extrae operandos solo si todas las opciones se conocen. Los valores de las opciones
/// no se confunden con rutas. Las opciones con valor se admiten separadas o con «=».
fn options<'a>(
    args: &[&'a str],
    exact: &[&str],
    short: &str,
    values: &[&str],
) -> Option<Vec<&'a str>> {
    let mut operands = Vec::new();
    let mut args = args.iter().copied();
    while let Some(a) = args.next() {
        if a == "--" {
            operands.extend(args);
            break;
        }
        if exact.contains(&a) {
            continue;
        }
        if values.contains(&a) {
            args.next()?;
            continue;
        }
        if a.split_once('=')
            .is_some_and(|(key, _)| values.contains(&key))
        {
            continue;
        }
        if let Some(flags) = a.strip_prefix('-').filter(|s| !s.is_empty()) {
            if flags.chars().all(|c| short.contains(c)) {
                continue;
            }
            return None;
        }
        operands.push(a);
    }
    Some(operands)
}

/// El directorio del turno no es necesariamente un proyecto. Para afirmar que se
/// escribe dentro necesitamos un worktree y resolver también enlaces de los ancestros.
pub(crate) fn write_effect(path: &str, cwd: Option<&Path>, root: Option<&Path>) -> ApprovalEffect {
    if path.is_empty() || path.starts_with('~') || path.contains(['*', '?', '[']) {
        return Unknown;
    }
    let path = Path::new(path);
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else if let Some(cwd) = cwd {
        cwd.join(path)
    } else {
        return Unknown;
    };
    if absolute
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Unknown;
    }
    let Some(root) = root.and_then(|p| p.canonicalize().ok()) else {
        return Unknown;
    };
    for ancestor in absolute.ancestors() {
        match ancestor.canonicalize() {
            Ok(dir) => {
                return if dir.starts_with(&root) {
                    Project
                } else {
                    Outside
                };
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound
                    && ancestor
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {}
            Err(_) => return Unknown,
        }
    }
    Unknown
}

fn location(paths: &[&str], default: &str) -> String {
    if paths.is_empty() {
        return default.into();
    }
    let mut names = paths
        .iter()
        .take(2)
        .map(|p| {
            if *p == "-" {
                "la entrada".into()
            } else if *p == "." {
                "la carpeta actual".into()
            } else {
                format!("«{p}»")
            }
        })
        .collect::<Vec<_>>()
        .join(" y ");
    if paths.len() > 2 {
        names.push_str(" y otras rutas");
    }
    names
}

static AWK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"^(?:(?:NR\s*(?:>=|<=|==|>|<)\s*[0-9]+|/[^/\\\n]+/)\s*(?:&&\s*|\|\|\s*))*(?:NR\s*(?:>=|<=|==|>|<)\s*[0-9]+|/[^/\\\n]+/)?\s*\{\s*print(?:\s+(?:NR|\$[0-9]+|"[^"\\\n]*")(?:\s*[,]?\s*(?:NR|\$[0-9]+|"[^"\\\n]*"))*)?\s*\}$"#
).unwrap_or_else(|e| panic!("patrón awk inválido: {e}"))
});

static SED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[0-9]+|\$|/[^/\\\n]+/)(?:,(?:[0-9]+|\$|/[^/\\\n]+/))?p$")
        .unwrap_or_else(|e| panic!("patrón sed inválido: {e}"))
});

pub(super) fn describe(
    prog: &str,
    args: &[Word],
    cwd: Option<&Path>,
    root: Option<&Path>,
) -> Option<Intent> {
    if args.iter().any(|w| w.unknown) {
        return None;
    }
    let args: Vec<_> = args.iter().map(|w| w.text.as_str()).collect();
    let a = args.as_slice();
    let (phrase, effect, risk) = match prog {
        "ls" => (
            format!(
                "Enumera el contenido de {}.",
                location(
                    &options(
                        a,
                        &["--color=auto", "--color=never", "--all", "--human-readable"],
                        "lAah1dRtrFS",
                        &[]
                    )?,
                    "la carpeta actual"
                )
            ),
            Read,
            Low,
        ),
        "cat" => (
            format!(
                "Muestra el contenido de {}.",
                location(
                    &options(a, &["--number", "--number-nonblank"], "AbEnstTuv", &[])?,
                    "la entrada"
                )
            ),
            Read,
            Low,
        ),
        "head" | "tail" => (
            format!(
                "Muestra el {} de {}.",
                if prog == "head" { "principio" } else { "final" },
                location(
                    &options(a, &[], "qv", &["-n", "--lines", "-c", "--bytes"])?,
                    "la entrada"
                )
            ),
            Read,
            Low,
        ),
        "wc" => (
            format!(
                "Cuenta líneas, palabras o bytes en {}.",
                location(
                    &options(
                        a,
                        &["--lines", "--words", "--bytes", "--chars"],
                        "lwmcL",
                        &[]
                    )?,
                    "la entrada"
                )
            ),
            Read,
            Low,
        ),
        "pwd" if a.iter().all(|v| matches!(*v, "-P" | "-L")) => {
            ("Muestra la carpeta actual.".into(), Read, Low)
        }
        "uname"
            if a.iter()
                .all(|v| matches!(*v, "-a" | "-s" | "-r" | "-m" | "-v" | "-p" | "-o")) =>
        {
            ("Consulta los datos del sistema.".into(), Read, Low)
        }
        "stat" | "file" => (
            format!(
                "Consulta información sobre {}.",
                location(
                    &options(
                        a,
                        &["--mime", "--mime-type"],
                        if prog == "stat" { "L" } else { "bL" },
                        &[]
                    )?,
                    "los ficheros indicados"
                )
            ),
            Read,
            Low,
        ),
        "echo" | "printf"
            if a.iter()
                .all(|v| !v.starts_with('-') || matches!(*v, "-n" | "-e" | "-E")) =>
        {
            ("Muestra texto en la salida.".into(), Read, Low)
        }
        "cd" if a.len() == 1 && !a[0].starts_with('-') => (
            format!("Entra en {} para las siguientes órdenes.", location(a, "")),
            Read,
            Low,
        ),
        "sed" => {
            let (script, paths) = match a {
                ["-n", "-e", script, paths @ ..] | ["-n", script, paths @ ..] => (*script, paths),
                _ => return None,
            };
            if !(SED.is_match(script) || script == "p") {
                return None;
            }
            let paths = options(paths, &[], "", &[])?;
            (
                format!(
                    "Muestra líneas seleccionadas de {}.",
                    location(&paths, "la entrada")
                ),
                Read,
                Low,
            )
        }
        "awk" => {
            let [script, paths @ ..] = a else { return None };
            // El delimitador de la shell ya se quitó. No se analiza AWK general.
            if script.contains("system")
                || script.contains("getline")
                || !AWK.is_match(script)
                || paths.iter().any(|p| p.starts_with('-') || p.contains('='))
            {
                return None;
            }
            let phrase = if script.contains("/^fn ") && script.contains("NR") {
                "Busca en qué líneas empiezan unas funciones en"
            } else {
                "Selecciona líneas o campos de"
            };
            (
                format!("{phrase} {}.", location(paths, "la entrada")),
                Read,
                Low,
            )
        }
        "rg" | "grep" => {
            let ops = options(
                a,
                &[
                    "--no-config",
                    "--line-number",
                    "--ignore-case",
                    "--fixed-strings",
                    "--no-heading",
                    "--hidden",
                    "--files",
                    "--no-ignore",
                    "--color=never",
                    "--color=auto",
                ],
                "nHhirlLqvswFxucobIZaRA",
                &[
                    "-A",
                    "-B",
                    "-C",
                    "--after-context",
                    "--before-context",
                    "--context",
                    "-g",
                    "--glob",
                    "-m",
                    "--max-count",
                ],
            )?;
            if prog == "rg" && a.contains(&"--files") {
                (
                    format!(
                        "Enumera los ficheros de {}.",
                        location(&ops, "la carpeta actual")
                    ),
                    Read,
                    Low,
                )
            } else {
                ops.first()?;
                (
                    format!(
                        "Busca coincidencias en {}.",
                        location(
                            &ops[1..],
                            if prog == "rg" {
                                "la carpeta actual o la entrada"
                            } else {
                                "la entrada"
                            }
                        )
                    ),
                    Read,
                    Low,
                )
            }
        }
        "find" => {
            let mut args = a.iter().copied().peekable();
            let mut paths = Vec::new();
            while args
                .peek()
                .is_some_and(|s| !s.starts_with('-') && !matches!(*s, "!" | "(" | ")"))
            {
                paths.push(args.next()?);
            }
            while let Some(token) = args.next() {
                match token {
                    "-name" | "-iname" | "-path" | "-type" | "-maxdepth" | "-mindepth" => {
                        args.next()?;
                    }
                    "-print" | "-print0" | "-empty" | "-o" | "-a" | "-not" | "!" => {}
                    _ => return None,
                }
            }
            (
                format!(
                    "Busca ficheros o carpetas en {}.",
                    location(&paths, "la carpeta actual")
                ),
                Read,
                Low,
            )
        }
        "git" => return git(a),
        "cargo" => {
            let [sub, rest @ ..] = a else { return None };
            if *sub == "publish" && rest == ["--dry-run"] {
                return Some(Intent {
                    phrase: "Prepara y comprueba el paquete de Rust sin publicarlo.".into(),
                    effect: Execute,
                    risk: Medium,
                });
            }
            let phrase = match *sub {
                "build" => "Compila el proyecto de Rust.",
                "check" => "Comprueba si compila el proyecto de Rust.",
                "test" => "Ejecuta las pruebas del proyecto de Rust.",
                "clippy" => "Compila y revisa el código Rust en busca de avisos.",
                _ => return None,
            };
            let (rest, forwarded) = rest
                .iter()
                .position(|v| *v == "--")
                .map_or((rest, &[][..]), |at| (&rest[..at], &rest[at + 1..]));
            if !matches!(
                (*sub, forwarded),
                (_, [])
                    | ("clippy", ["-D", "warnings"])
                    | (
                        "test",
                        [
                            "--nocapture"
                                | "--exact"
                                | "--ignored"
                                | "--include-ignored"
                                | "--list"
                        ]
                    )
            ) {
                return None;
            }
            options(
                rest,
                &[
                    "--all",
                    "--workspace",
                    "--locked",
                    "--offline",
                    "--release",
                    "--all-targets",
                    "--all-features",
                    "--no-default-features",
                    "--lib",
                    "--tests",
                    "--doc",
                    "--no-run",
                    "--quiet",
                ],
                "qv",
                &[
                    "-p",
                    "--package",
                    "--test",
                    "--bin",
                    "--features",
                    "-j",
                    "--jobs",
                    "--exclude",
                ],
            )?;
            (phrase.into(), Execute, Low)
        }
        "scripts/check.sh" | "./scripts/check.sh" if a.iter().all(|v| *v == "--rapido") => (
            "Ejecuta las comprobaciones del proyecto.".into(),
            Execute,
            Low,
        ),
        "bash" | "sh"
            if matches!(
                a,
                ["scripts/check.sh" | "./scripts/check.sh"]
                    | ["scripts/check.sh" | "./scripts/check.sh", "--rapido"]
            ) =>
        {
            (
                "Ejecuta las comprobaciones del proyecto.".into(),
                Execute,
                Low,
            )
        }
        "npm" => {
            let [sub, rest @ ..] = a else { return None };
            match *sub {
                "test" if rest.is_empty() => (
                    "Ejecuta las pruebas del proyecto de Node.".into(),
                    Execute,
                    Low,
                ),
                "run" if rest == ["build"] => (
                    "Ejecuta la compilación del proyecto de Node.".into(),
                    Execute,
                    Low,
                ),
                "run" if rest == ["check"] || rest == ["test"] || rest == ["test:unit"] => (
                    format!(
                        "Ejecuta la comprobación «{}» del proyecto de Node.",
                        rest[0]
                    ),
                    Execute,
                    Low,
                ),
                "run" if rest.len() == 1 && !rest[0].starts_with('-') => (
                    format!("Ejecuta el script «{}» definido por el proyecto.", rest[0]),
                    Execute,
                    Medium,
                ),
                "ci" | "install"
                    if rest
                        .iter()
                        .all(|v| matches!(*v, "--no-audit" | "--no-fund" | "--ignore-scripts")) =>
                {
                    (
                        "Instala las dependencias del proyecto de Node.".into(),
                        Internet,
                        Medium,
                    )
                }
                _ => return None,
            }
        }
        "mkdir" | "cp" | "mv" | "rm" => {
            let flags = match prog {
                "mkdir" => "pv",
                "cp" => "aRrpnvif",
                "mv" => "nvif",
                _ => "rRfvdiI",
            };
            let ops = options(a, &[], flags, &[])?;
            ops.first()?;
            let (action, paths, risk) = match prog {
                "mkdir" => ("Crea la carpeta", ops.as_slice(), Medium),
                "cp" | "mv" if ops.len() >= 2 => (
                    if prog == "cp" { "Copia" } else { "Mueve" },
                    if prog == "cp" {
                        &ops[ops.len() - 1..]
                    } else {
                        ops.as_slice()
                    },
                    Medium,
                ),
                "rm" => ("Borra", ops.as_slice(), High),
                _ => return None,
            };
            let phrase = if matches!(prog, "cp" | "mv") {
                format!(
                    "{action} {} a {}.",
                    location(&ops[..ops.len() - 1], ""),
                    location(&ops[ops.len() - 1..], "")
                )
            } else {
                format!("{action} {}.", location(&ops, ""))
            };
            let effect = paths
                .iter()
                .map(|p| write_effect(p, cwd, root))
                .max()
                .unwrap_or(Unknown);
            (phrase, effect, risk)
        }
        "curl" => {
            let urls = options(
                a,
                &["--silent", "--show-error", "--fail", "--location", "--head"],
                "sSfLI",
                &["-o", "--output"],
            )?;
            if urls.is_empty()
                || !urls
                    .iter()
                    .all(|u| u.starts_with("https://") || u.starts_with("http://"))
            {
                return None;
            }
            let mut outputs = Vec::new();
            let mut flags = a.iter().copied();
            while let Some(flag) = flags.next() {
                match flag {
                    "--" => break,
                    "-o" | "--output" => outputs.push(flags.next()?),
                    _ if let Some(path) = flag.strip_prefix("--output=") => outputs.push(path),
                    _ => {}
                }
            }
            let phrase = if outputs.is_empty() || outputs.iter().all(|p| *p == "-") {
                "Consulta una dirección en internet.".into()
            } else {
                format!(
                    "Descarga contenido de internet y lo guarda en {}.",
                    location(&outputs, "")
                )
            };
            (phrase, Internet, Medium)
        }
        _ => return None,
    };
    Some(Intent {
        phrase,
        effect,
        risk,
    })
}

fn git(args: &[&str]) -> Option<Intent> {
    let (args, dir) = if let ["-C", dir, rest @ ..] = args {
        (rest, Some(*dir))
    } else {
        (args, None)
    };
    let [sub, rest @ ..] = args else { return None };
    let (action, effect, risk) = match *sub {
        "status" => ("Muestra el estado del repositorio", Read, Low),
        "diff" => ("Muestra las diferencias del repositorio", Read, Low),
        "log" => ("Muestra el historial de commits", Read, Low),
        "show" => ("Muestra el detalle de un commit u objeto", Read, Low),
        "branch" if rest.is_empty() || rest == ["--list"] => {
            ("Enumera las ramas locales", Read, Low)
        }
        "rev-parse" if matches!(rest, ["--show-toplevel" | "--is-inside-work-tree" | "HEAD"]) => {
            return Some(Intent {
                phrase: "Consulta información del repositorio de Git.".into(),
                effect: Read,
                risk: Low,
            });
        }
        "fetch" => ("Trae commits y referencias del remoto", Internet, Medium),
        "push" => ("Publica cambios en el remoto", Internet, High),
        "add" => ("Prepara ficheros para el siguiente commit", Unknown, Medium),
        "commit" => (
            "Guarda los cambios preparados en un commit local",
            Unknown,
            Medium,
        ),
        _ => return None,
    };
    let value_options: &[&str] = match *sub {
        "log" | "show" => &["-n", "--max-count"],
        "commit" => &["-m", "--message"],
        _ => &[],
    };
    let paths = options(
        rest,
        &[
            "--short",
            "--porcelain",
            "--porcelain=v1",
            "--porcelain=v2",
            "--stat",
            "--name-only",
            "--name-status",
            "--cached",
            "--staged",
            "--oneline",
            "--no-ext-diff",
            "--no-textconv",
            "--list",
            "--all",
        ],
        "sbp",
        value_options,
    )?;
    let phrase = if let Some(dir) = dir {
        format!("{action} en {}.", location(&[dir], ""))
    } else if paths.is_empty() {
        format!("{action}.")
    } else {
        format!("{action} para {}.", location(&paths, ""))
    };
    Some(Intent {
        phrase,
        effect,
        risk,
    })
}
