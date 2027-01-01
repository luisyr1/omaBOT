//! Explicación de una orden de shell (#341): qué se ejecuta de verdad, qué toca y cuánto
//! riesgo tiene, para la tarjeta de aprobación y para que una regla `allow` no case con lo
//! que va envuelto.
//!
//! Usa el mismo analizador léxico que el suelo de seguridad (comillas, escapes, heredocs,
//! sustituciones, tuberías…) y desenvuelve igual `env`, `sudo`, `sh -c`, `bash -lc`, `eval`,
//! `xargs`, `timeout`… Cada orden simple que se ejecutaría es una [`CommandPart`], con los
//! envoltorios que llevaba delante y si iba anidada (dentro de `sh -c`, `eval`, `$(…)` o un
//! heredoc que lee una shell).
//!
//! Lo que esconde lo que ejecuta queda en [`CommandExplanation::opaque`]: un programa que sale
//! de una variable, un texto de `eval`/`sh -c` con variables o sustituciones, un intérprete que
//! lee su programa de una tubería (`base64 -d | sh`, `echo … | bash`) o de un heredoc en otro
//! lenguaje. Lo que no se puede leer entero (comillas sin cerrar, demasiado anidado o largo)
//! deja `parsed = false`. En los dos casos, una regla `allow` con comodines no lo cubre.

use std::path::Path;

use omabot_proto::{ApprovalEffect, ApprovalRisk, questions::UNKNOWN_APPROVAL_SUMMARY};

use super::approval_intent::{self, write_effect};

use super::{
    MAX_DEPTH, MAX_LEN, SHELLS, Simple, Unwrapped, Word, assignment, basename, has_flag,
    is_downloader, is_interpreter, joined, lex, operands, parse, reads_stdin, unwrap,
};

/// Envoltorios que no cambian lo que hace la orden (no dan privilegios ni ejecutan texto):
/// con ellos delante, una regla de la orden de dentro la sigue cubriendo.
const BENIGN_WRAPPERS: &[&str] = &[
    "env", "time", "nice", "ionice", "nohup", "timeout", "stdbuf", "command", "exec", "builtin",
];
/// Envoltorios que conocemos (para nombrarlos en la tarjeta).
const WRAPPERS: &[&str] = &[
    "sudo",
    "doas",
    "run0",
    "pkexec",
    "env",
    "nice",
    "ionice",
    "nohup",
    "chronic",
    "unbuffer",
    "setsid",
    "exec",
    "time",
    "command",
    "builtin",
    "stdbuf",
    "systemd-run",
    "systemd-inhibit",
    "chrt",
    "taskset",
    "firejail",
    "timeout",
    "watch",
    "flock",
    "xargs",
    "busybox",
    "proxychains",
    "proxychains4",
    "torsocks",
    "caffeinate",
];
/// Directorios del sistema donde un programa por su ruta completa es el mismo que por su
/// nombre (`/usr/bin/git` → `git`).
const SYSTEM_BIN_DIRS: &[&str] = &["/usr/bin", "/bin", "/usr/local/bin", "/usr/sbin", "/sbin"];
/// Elementos máximos de cada lista de la explicación.
const MAX_ITEMS: usize = 20;

/// Una orden simple que se ejecutaría.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandPart {
    /// Programa (como se escribió) y argumentos, en una línea.
    pub text: String,
    /// Igual, con el programa por su nombre si se escribió con su ruta en un directorio del
    /// sistema (`/usr/bin/git status` → `git status`). Si no, igual que `text`.
    pub canonical: String,
    /// Palabras de `canonical`.
    pub words: Vec<String>,
    /// Envoltorios que llevaba delante (`sudo`, `env`, `sh -c`, `eval`, `$(…)`…).
    pub wrappers: Vec<String>,
    /// Va dentro de un texto que ejecuta otra shell (`sh -c`, `eval`, `$(…)`, heredoc).
    pub nested: bool,
    /// Escribe en un fichero por redirección.
    pub redirects: bool,
}

impl CommandPart {
    /// ¿Solo lleva envoltorios que no cambian lo que hace (y no va anidada)?
    pub(crate) fn plainly_wrapped(&self) -> bool {
        !self.nested
            && self
                .wrappers
                .iter()
                .all(|w| BENIGN_WRAPPERS.contains(&w.as_str()))
    }
}

/// Lo que se sabe de una orden.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CommandExplanation {
    /// Se ha podido leer entera.
    /// Veto del puente calculado sobre todas las etapas, no sobre el resumen recortado.
    forbidden: Option<&'static str>,
    pub parsed: bool,
    /// Por qué no (si no).
    pub problem: Option<String>,
    pub parts: Vec<CommandPart>,
    /// Por qué esconde lo que ejecuta (si lo hace).
    pub opaque: Vec<String>,
    /// Avisos para la persona (irreversible, privilegios, red…), sin repetir.
    pub warnings: Vec<String>,
    /// Ficheros que escribe, borra, mueve o cambia.
    pub touches: Vec<String>,
    pub risk: ApprovalRisk,
    pub unclassified: bool,
    pub effect: Option<ApprovalEffect>,
    phrases: Vec<String>,
    undescribed: bool,
    changed_dir: bool,
}

impl CommandExplanation {
    /// ¿Puede ir encerrada sin preguntar (#1765)? No hace falta saber qué hace, porque no puede
    /// salir de la carpeta. Sí que se lea entera, que no esconda lo que ejecuta, que no traiga un
    /// peligro reconocido (borrar, publicar, privilegios…) y que no pida descargar.
    pub(crate) fn confinable(&self) -> bool {
        self.parsed
            && self.opaque.is_empty()
            && self.risk < ApprovalRisk::High
            && !self.parts.is_empty()
            && self.parts.iter().all(|part| {
                part.plainly_wrapped()
                    && !part.words.first().is_some_and(|w| is_downloader(w))
                    && !runs_for_each_file(&part.words)
            })
    }

    /// Si no se puede ver qué se ejecuta, conserva la guarda conservadora anterior.
    pub(crate) fn forbidden(&self, original: &str) -> Option<&'static str> {
        self.forbidden.or_else(|| {
            (!self.parsed || !self.opaque.is_empty())
                .then(|| crate::hub::approvals::prose_forbidden(original))
                .flatten()
        })
    }

    fn warn(&mut self, risk: ApprovalRisk, text: impl Into<String>) {
        self.risk = self.risk.max(risk);
        let text = text.into();
        if self.warnings.len() < MAX_ITEMS && !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    fn hide(&mut self, why: impl Into<String>) {
        self.risk = ApprovalRisk::High;
        let why = why.into();
        if self.opaque.len() < MAX_ITEMS && !self.opaque.contains(&why) {
            self.opaque.push(why);
        }
    }

    fn touch(&mut self, path: &str) {
        let path = path.trim();
        if !path.is_empty()
            && self.touches.len() < MAX_ITEMS
            && !self.touches.iter().any(|t| t == path)
        {
            self.touches.push(path.to_owned());
        }
    }

    /// Regla `allow` por prefijo que se le puede sugerir a la persona (#345): solo para una
    /// orden simple, sin envoltorios ni redirecciones, que se lee entera y es de riesgo bajo;
    /// nunca para intérpretes, shells ni descargas (`Bash(python3:*)` lo permitiría todo).
    pub(crate) fn suggested_rule(&self) -> Option<omabot_proto::PermissionRule> {
        let [part] = self.parts.as_slice() else {
            return None;
        };
        if !self.parsed
            || !self.opaque.is_empty()
            || self.unclassified
            || self.risk != ApprovalRisk::Low
            || part.nested
            || part.redirects
            || !part.wrappers.is_empty()
        {
            return None;
        }
        let prog = basename(part.words.first()?);
        if is_interpreter(prog)
            || is_downloader(prog)
            || WRAPPERS.contains(&prog)
            || matches!(
                prog,
                "source" | "." | "eval" | "find" | "xargs" | "awk" | "sed" | "rg" | "grep" | "cd"
            )
        {
            return None;
        }
        let words: Vec<&str> = part.words.iter().map(String::as_str).collect();
        omabot_proto::permissions::suggest_command_rule(&words)
    }

    pub(crate) fn summary(&self) -> String {
        if self.undescribed || !self.parsed || self.phrases.is_empty() || !self.opaque.is_empty() {
            UNKNOWN_APPROVAL_SUMMARY.into()
        } else {
            self.phrases.join(" ")
        }
    }

    fn effect(&mut self, effect: ApprovalEffect) {
        self.effect = Some(self.effect.map_or(effect, |previous| previous.max(effect)));
    }
}

/// Explica `cmd`. `cwd`, el directorio del turno, sirve para avisar de las rutas que salen de
/// él.
pub(crate) fn explain_command(cmd: &str, cwd: Option<&Path>) -> CommandExplanation {
    explain_in_project(cmd, cwd, None)
}

pub(crate) fn explain_in_project(
    cmd: &str,
    cwd: Option<&Path>,
    root: Option<&Path>,
) -> CommandExplanation {
    let mut out = CommandExplanation {
        parsed: true,
        ..Default::default()
    };
    if cmd.len() > MAX_LEN {
        out.parsed = false;
        out.problem = Some("la orden es demasiado larga para analizarla".into());
    } else {
        walk(cmd, cwd, root, &[], false, 0, &mut out);
    }
    if !out.parsed {
        out.risk = ApprovalRisk::High;
        if let Some(p) = &out.problem {
            let p = format!("no se puede leer entera: {p}");
            out.warn(ApprovalRisk::High, p);
        }
    }
    if !out.opaque.is_empty() {
        let hidden = out.opaque.clone();
        for h in hidden {
            out.warn(ApprovalRisk::High, h);
        }
    }
    if !out.parsed || !out.opaque.is_empty() || out.undescribed || out.phrases.is_empty() {
        out.effect(ApprovalEffect::Unknown);
        // Conserva los avisos y la gravedad de los peligros detectados, aunque
        // no conste qué hace la orden completa.
        if out.undescribed || out.risk == ApprovalRisk::Low {
            out.unclassified = true;
            out.risk = out.risk.max(ApprovalRisk::Medium);
        }
    }
    out
}

/// `find -exec`, `fd -x` y parecidas ejecutan por cada fichero algo que aquí no se analiza: puede
/// ser un borrado.
fn runs_for_each_file(words: &[String]) -> bool {
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let program = program.rsplit('/').next().unwrap_or(program);
    let has = |options: &[&str]| args.iter().any(|arg| options.contains(&arg.as_str()));
    match program {
        "find" | "gfind" | "bfs" => has(&["-exec", "-execdir", "-ok", "-okdir", "-delete"]),
        "fd" | "fdfind" => args.iter().any(|arg| {
            arg.starts_with("--exec")
                // También agrupadas: `-Hx`.
                || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains(['x', 'X']))
        }),
        "parallel" | "rush" | "entr" => true,
        _ => false,
    }
}

fn walk(
    cmd: &str,
    cwd: Option<&Path>,
    root: Option<&Path>,
    outer: &[String],
    nested: bool,
    depth: usize,
    out: &mut CommandExplanation,
) {
    if depth > MAX_DEPTH {
        out.parsed = false;
        out.problem = Some("anida demasiadas shells o sustituciones".into());
        return;
    }
    let (toks, bodies) = match lex(cmd, None) {
        Ok(t) => t,
        Err(e) => {
            out.parsed = false;
            out.problem = Some(e);
            return;
        }
    };
    let stages = parse(toks, &bodies);
    let isolated = stages.len() == 1;
    for stage in stages {
        stage_parts(&stage, cwd, root, outer, nested, depth, isolated, out);
        if !out.parsed {
            return;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stage_parts(
    stage: &Simple,
    cwd: Option<&Path>,
    root: Option<&Path>,
    outer: &[String],
    nested: bool,
    depth: usize,
    isolated: bool,
    out: &mut CommandExplanation,
) {
    use crate::hub::approvals::{SECRET_FORBIDDEN, mentions_secrets};
    if out.forbidden.is_none()
        && (stage
            .outs
            .iter()
            .chain(&stage.data)
            .any(|w| mentions_secrets(&w.text))
            || stage.stdin_text.as_deref().is_some_and(mentions_secrets)
            || stage
                .words
                .iter()
                .any(|w| assignment(w).is_some() && mentions_secrets(&w.text)))
    {
        out.forbidden = Some(SECRET_FORBIDDEN);
    }
    // Redirecciones: ficheros que escribe.
    let mut redirects = false;
    for o in &stage.outs {
        if !matches!(
            o.text.as_str(),
            "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty"
        ) {
            redirects = true;
            let effect = if o.unknown || o.glob || out.changed_dir || nested {
                ApprovalEffect::Unknown
            } else {
                write_effect(&o.text, cwd, root)
            };
            out.effect(effect);
            out.touch(&o.text);
            check_path(&o.text, o.unknown, cwd, out);
            out.warn(
                ApprovalRisk::Medium,
                format!("escribe en «{}» (redirección)", o.text),
            );
        }
    }
    // Lo que va dentro de `$(…)`, `` `…` `` y `<(…)` también se ejecuta.
    for w in stage.words.iter().chain(&stage.outs).chain(&stage.data) {
        for sub in &w.subs {
            let mut wrappers = outer.to_vec();
            wrappers.push("$(…)".into());
            walk(sub, cwd, root, &wrappers, true, depth + 1, out);
        }
    }
    let unwrapped = unwrap(&stage.words);
    match unwrapped {
        Unwrapped::Nothing => {
            out.forbidden = out
                .forbidden
                .or_else(|| crate::hub::approvals::prose_forbidden(&joined(&stage.words).text));
        }
        Unwrapped::Unknown(words) => {
            let first = words.first().map(|w| w.text.clone()).unwrap_or_default();
            out.hide(format!(
                "el programa sale de una variable o una sustitución («{first}»): no se sabe \
                 cuál es hasta ejecutarlo"
            ));
        }
        Unwrapped::Script(w) => {
            let label = script_label(&stage.words);
            if w.unknown {
                out.hide(format!(
                    "{label} ejecuta un texto con variables o sustituciones: no se ve hasta \
                     ejecutarlo"
                ));
            } else {
                let mut wrappers = outer.to_vec();
                wrappers.extend(leading_wrappers(&stage.words));
                wrappers.push(label);
                walk(&w.text, cwd, root, &wrappers, true, depth + 1, out);
            }
        }
        Unwrapped::Cmd { prog, args, .. } => {
            let consumed = stage.words.len().saturating_sub(args.len() + 1);
            let written = stage
                .words
                .get(consumed)
                .map(|w| w.text.clone())
                .unwrap_or_else(|| prog.clone());
            let mut wrappers = outer.to_vec();
            wrappers.extend(leading_wrappers(&stage.words[..consumed]));
            let stdin = reads_stdin(&prog, &args);
            if stage.after_pipe && stdin {
                out.hide(format!(
                    "{prog} ejecuta lo que le llega por la tubería: no se ve qué programa es"
                ));
            }
            if stdin && let Some(text) = &stage.stdin_text {
                if SHELLS.contains(&prog.as_str()) {
                    let mut w = wrappers.clone();
                    w.push(format!("{prog} <<heredoc"));
                    walk(text, cwd, root, &w, true, depth + 1, out);
                } else {
                    out.hide(format!(
                        "{prog} ejecuta un programa que va en la propia orden (heredoc)"
                    ));
                }
            }
            if out.forbidden.is_none() {
                out.forbidden =
                    command_veto(&prog, &args, &stage.words[..consumed], stage, isolated);
            }
            let canonical_prog = canonical_program(&written);
            let arg_texts: Vec<String> = args.iter().map(|w| w.text.clone()).collect();
            let join = |p: &str| {
                std::iter::once(p.to_owned())
                    .chain(arg_texts.iter().cloned())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let words: Vec<String> = std::iter::once(canonical_prog.clone())
                .chain(arg_texts.iter().cloned())
                .collect();
            if wrappers
                .iter()
                .any(|w| matches!(w.as_str(), "sudo" | "doas" | "run0" | "pkexec" | "su"))
            {
                out.warn(ApprovalRisk::High, "con privilegios de administrador");
            }
            if wrappers.iter().any(|w| w == "xargs") {
                out.warn(
                    ApprovalRisk::Medium,
                    format!("{prog} recibe sus argumentos de la entrada (xargs): no se ven"),
                );
            }
            let plain_env = stage.words[..consumed].iter().all(|w| {
                assignment(w).is_none_or(|_| w.text.starts_with("RUST_LOG=") && !w.unknown)
            });
            let absolute_or_local = if out.changed_dir || nested { None } else { cwd };
            let intent = plain_env
                .then(|| approval_intent::describe(&canonical_prog, &args, absolute_or_local, root))
                .flatten();
            if let Some(intent) = intent {
                if out.phrases.len() < 4 {
                    let suffix = if stage.after_pipe {
                        " con el resultado anterior"
                    } else {
                        ""
                    };
                    let phrase = if suffix.is_empty() {
                        intent.phrase
                    } else {
                        format!("{}{}.", intent.phrase.trim_end_matches('.'), suffix)
                    };
                    out.phrases.push(phrase);
                } else if out.phrases.len() == 4 {
                    out.phrases.push("Hay más pasos en la orden exacta.".into());
                }
                out.effect(intent.effect);
                out.risk = out.risk.max(intent.risk);
            } else {
                out.undescribed = true;
            }
            if prog == "cd" {
                out.changed_dir = true;
            }
            assess(&prog, &args, cwd, out);
            if out.parts.len() < MAX_ITEMS * 2 {
                out.parts.push(CommandPart {
                    text: join(&written),
                    canonical: join(&canonical_prog),
                    words,
                    wrappers,
                    nested,
                    redirects,
                });
            }
        }
    }
}

/// `sh -c`, `bash -lc`, `eval`, `su -c`, `watch`… para la tarjeta.
fn script_label(words: &[Word]) -> String {
    let first = words
        .iter()
        .find(|w| assignment(w).is_none())
        .map(|w| basename(&w.text).to_owned())
        .unwrap_or_default();
    // Detrás de `env`, `sudo`…, el que de verdad ejecuta el texto.
    let runner = words
        .iter()
        .map(|w| basename(&w.text))
        .find(|p| SHELLS.contains(p) || matches!(*p, "eval" | "su" | "watch" | "flock"))
        .map(str::to_owned)
        .unwrap_or(first);
    if SHELLS.contains(&runner.as_str()) {
        let flags = words
            .iter()
            .skip_while(|w| basename(&w.text) != runner)
            .skip(1)
            .find(|w| w.text.starts_with('-'))
            .map(|w| w.text.clone())
            .unwrap_or_else(|| "-c".into());
        format!("{runner} {flags}")
    } else {
        runner
    }
}

/// Envoltorios conocidos de las palabras de delante (y `env` si hay asignaciones).
fn leading_wrappers(words: &[Word]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words {
        let name = basename(&w.text);
        let label = if assignment(w).is_some() {
            "env"
        } else if WRAPPERS.contains(&name) || SHELLS.contains(&name) || name == "eval" {
            name
        } else {
            continue;
        };
        if !out.iter().any(|o| o == label) {
            out.push(label.to_owned());
        }
    }
    out
}

/// El programa por su nombre si está en un directorio del sistema; si no, tal cual.
fn canonical_program(written: &str) -> String {
    let p = Path::new(written);
    if p.is_absolute()
        && let Some(n) = omabot_proto::permissions::normalize_path(written)
        && let Some((dir, name)) = n.rsplit_once('/')
        && SYSTEM_BIN_DIRS.contains(&dir)
        && !name.is_empty()
    {
        return name.to_owned();
    }
    written.to_owned()
}

/// Rutas relativas que suben por encima del directorio de trabajo.
fn check_path(path: &str, unknown: bool, cwd: Option<&Path>, out: &mut CommandExplanation) {
    if unknown || path.is_empty() {
        return;
    }
    if path.starts_with('/') || path.starts_with('~') {
        let inside = cwd.is_some_and(|c| {
            omabot_proto::permissions::normalize_path(path)
                .is_some_and(|n| Path::new(&n).starts_with(c))
        });
        if cwd.is_some() && !inside {
            out.warn(
                ApprovalRisk::Medium,
                format!("toca «{path}», fuera del directorio de trabajo"),
            );
        }
    } else if omabot_proto::permissions::normalize_path(path).is_none() {
        out.warn(
            ApprovalRisk::High,
            format!("«{path}» sale del directorio de trabajo"),
        );
    }
}

/// Las etapas interpretadas se comprueban por separado. Los filtros de cargo y los
/// literales que solo se imprimen no describen acciones. Si no conocemos la semántica
/// de una CLI, conservamos el veto conservador sobre sus argumentos reales.
fn command_veto(
    prog: &str,
    args: &[Word],
    prefix: &[Word],
    stage: &Simple,
    isolated: bool,
) -> Option<&'static str> {
    use crate::hub::approvals::{SECRET_FORBIDDEN, mentions_secrets, prose_forbidden};

    let literal = |w: &Word| !w.unknown && !w.glob;
    let cargo_filter = prog == "cargo"
        && args.first().is_some_and(|w| w.text == "test")
        && args.iter().all(|w| {
            literal(w)
                && w.text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_:".contains(&b))
                && !matches!(
                    w.text.as_str(),
                    "--config" | "--manifest-path" | "--target-dir"
                )
        });
    let text = |parts: &[Word]| joined(parts).text;
    let effective = format!(
        "{prog} {}",
        if cargo_filter {
            String::new()
        } else {
            text(args)
        }
    );
    if mentions_secrets(&text(prefix))
        || (matches!(prog, "echo" | "printf") && mentions_secrets(&effective))
    {
        return Some(SECRET_FORBIDDEN);
    }
    if isolated
        && matches!(prog, "echo" | "printf")
        && args.iter().all(literal)
        && stage.outs.is_empty()
        && !stage.after_pipe
    {
        return None;
    }
    if prog == "git"
        && args
            .first()
            .is_some_and(|w| matches!(w.text.as_str(), "diff" | "status" | "log"))
        && args.iter().all(literal)
    {
        return mentions_secrets(&effective).then_some(SECRET_FORBIDDEN);
    }
    prose_forbidden(&effective)
}

/// Riesgo, avisos y ficheros que toca un programa con sus argumentos.
fn assess(prog: &str, args: &[Word], cwd: Option<&Path>, out: &mut CommandExplanation) {
    use ApprovalRisk::{High, Medium};
    let ops = operands(args);
    let sub = ops.first().map(|w| w.text.as_str()).unwrap_or_default();
    let touch_ops = |out: &mut CommandExplanation, skip: usize| {
        for w in ops.iter().skip(skip) {
            out.touch(&w.text);
            check_path(&w.text, w.unknown, cwd, out);
        }
    };
    match prog {
        "rm" | "rmdir" | "shred" | "unlink" | "srm" => {
            touch_ops(out, 0);
            let rec = has_flag(args, 'r', &["--recursive"]) || has_flag(args, 'R', &[]);
            out.warn(
                High,
                if rec {
                    "borra en recursivo: no se puede deshacer"
                } else {
                    "borra ficheros: no se puede deshacer"
                },
            );
        }
        "dd" => {
            for w in args {
                if let Some(of) = w.text.strip_prefix("of=") {
                    out.touch(of);
                }
            }
            out.warn(High, "dd escribe en bruto: no se puede deshacer");
        }
        p if p.starts_with("mkfs") || matches!(p, "wipefs" | "fdisk" | "parted" | "sfdisk") => {
            touch_ops(out, 0);
            out.warn(
                High,
                "formatea o reparticiona un disco: no se puede deshacer",
            );
        }
        "truncate" => {
            touch_ops(out, 0);
            out.warn(High, "vacía o recorta ficheros: no se puede deshacer");
        }
        "find" if args.iter().any(|w| w.text == "-delete") => {
            touch_ops(out, 0);
            out.warn(
                High,
                "find -delete borra lo que encuentra: no se puede deshacer",
            );
        }
        "find"
            if args
                .iter()
                .any(|w| matches!(w.text.as_str(), "-exec" | "-execdir")) =>
        {
            out.warn(
                Medium,
                "find ejecuta una orden por cada fichero que encuentra",
            );
        }
        "mv" => {
            touch_ops(out, 0);
            out.warn(Medium, "mueve ficheros y puede sobrescribir el destino");
        }
        "cp" | "install" | "rsync" => {
            touch_ops(out, 0);
            if prog == "rsync" && args.iter().any(|w| w.text.starts_with("--delete")) {
                out.warn(
                    High,
                    "rsync --delete borra en el destino lo que no está en el origen",
                );
            } else {
                out.warn(Medium, "copia ficheros y puede sobrescribir el destino");
            }
        }
        "ln" | "touch" | "mkdir" | "tee" => {
            touch_ops(out, 0);
            out.warn(Medium, "crea o cambia ficheros");
        }
        "chmod" | "chown" | "chgrp" | "setfacl" => {
            touch_ops(out, 1);
            out.warn(Medium, "cambia permisos o dueños de ficheros");
        }
        "sed" | "perl" if args.iter().any(|w| w.text.starts_with("-i")) => {
            touch_ops(out, 1);
            out.warn(Medium, "edita ficheros en el sitio");
        }
        "kill" | "pkill" | "killall" => out.warn(Medium, "termina procesos"),
        "systemctl" | "service"
            if matches!(
                sub,
                "stop" | "restart" | "disable" | "mask" | "kill" | "reboot" | "poweroff"
            ) =>
        {
            out.warn(High, "para o cambia servicios del sistema")
        }
        "reboot" | "poweroff" | "shutdown" | "halt" => {
            out.warn(High, "apaga o reinicia la máquina")
        }
        "git" => assess_git(args, out),
        "gh" | "tea" if matches!(sub, "release" | "pr" | "issue" | "api" | "repo") => {
            out.warn(High, "actúa en la forja con tu cuenta: lo ve más gente")
        }
        "cargo" if args.len() == 2 && sub == "publish" && args[1].text == "--dry-run" => {
            out.warn(Medium, "empaqueta sin publicar; puede consultar internet");
        }
        "cargo" | "npm" | "pnpm" | "yarn" | "twine" | "gem" | "poetry"
            if sub == "publish" || (prog == "twine" && sub == "upload") =>
        {
            out.warn(High, "publica un paquete: no se puede retirar del todo")
        }
        "cargo" if sub == "install" => out.warn(Medium, "instala programas"),
        "npm" | "pnpm" | "yarn" | "pip" | "pip3" | "pipx" | "gem" | "bun"
            if matches!(sub, "install" | "i" | "add" | "ci") =>
        {
            out.warn(Medium, "instala paquetes de internet")
        }
        "pacman" | "yay" | "paru" | "apt" | "apt-get" | "dnf" | "zypper" | "apk" | "flatpak"
        | "snap" => out.warn(High, "instala o quita paquetes del sistema"),
        "docker" | "podman"
            if matches!(sub, "rm" | "rmi" | "prune" | "system" | "volume" | "kill") =>
        {
            out.warn(High, "borra contenedores, imágenes o volúmenes")
        }
        "ssh" | "scp" | "sftp" | "mosh" => out.warn(Medium, "se conecta a otra máquina"),
        "source" | "." => {
            out.warn(
                Medium,
                format!("ejecuta el fichero «{sub}» en esta misma shell"),
            );
        }
        p if is_downloader(p) => {
            let sends = args.iter().any(|w| {
                let t = w.text.as_str();
                matches!(
                    t,
                    "-d" | "--data"
                        | "--data-raw"
                        | "--data-binary"
                        | "--data-urlencode"
                        | "-F"
                        | "--form"
                        | "-T"
                        | "--upload-file"
                        | "--post-data"
                        | "--post-file"
                        | "--json"
                ) || t.starts_with("--data")
                    || t.starts_with("--post")
            }) || args.windows(2).any(|w| {
                matches!(w[0].text.as_str(), "-X" | "--request" | "--method")
                    && !w[1].text.eq_ignore_ascii_case("GET")
                    && !w[1].text.eq_ignore_ascii_case("HEAD")
            });
            if sends {
                out.warn(High, "envía datos fuera de la máquina");
            } else {
                out.warn(Medium, "descarga de internet");
            }
        }
        p if is_interpreter(p) => {
            let inline = args
                .iter()
                .any(|w| matches!(w.text.as_str(), "-c" | "-e" | "-E" | "--eval" | "-r"));
            if inline {
                out.warn(
                    Medium,
                    format!("{p} ejecuta un programa que va escrito en la propia orden"),
                );
            } else if !SHELLS.contains(&p) {
                out.warn(Medium, format!("{p} ejecuta un programa"));
            }
        }
        _ => {}
    }
}

fn assess_git(args: &[Word], out: &mut CommandExplanation) {
    use ApprovalRisk::{High, Medium};
    // Salta las opciones globales (`-C dir`, `-c clave=valor`, `--git-dir=…`).
    let mut i = 0;
    while let Some(w) = args.get(i) {
        match w.text.as_str() {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" => i += 2,
            t if t.starts_with('-') => i += 1,
            _ => break,
        }
    }
    let Some(sub) = args.get(i).map(|w| w.text.as_str()) else {
        return;
    };
    let rest = &args[i + 1..];
    let has = |f: &str| {
        rest.iter()
            .any(|w| w.text == f || w.text.starts_with(&format!("{f}=")))
    };
    match sub {
        "push" => {
            if has("--force") || has("-f") || has("--force-with-lease") || has("--mirror") {
                out.warn(High, "fuerza un push: reescribe la historia del remoto");
            } else if has("--delete") || has("-d") || rest.iter().any(|w| w.text.starts_with(':')) {
                out.warn(High, "borra ramas o etiquetas del remoto");
            } else {
                out.warn(High, "publica commits en el remoto: lo ve más gente");
            }
        }
        "reset" if has("--hard") => out.warn(High, "git reset --hard tira los cambios sin guardar"),
        "clean" => out.warn(High, "git clean borra ficheros sin seguimiento"),
        "checkout" | "restore" if has("--") || has(".") || has("--staged") => {
            out.warn(High, "descarta cambios sin guardar")
        }
        "branch"
            if has_flag(rest, 'D', &[])
                || (has_flag(rest, 'd', &["--delete"]) && has_flag(rest, 'f', &["--force"])) =>
        {
            out.warn(High, "borra la rama aunque tenga trabajo sin integrar")
        }
        "branch" if has_flag(rest, 'd', &["--delete"]) => {
            out.warn(Medium, "borra la rama solo si ya está integrada")
        }
        "worktree"
            if rest.first().is_some_and(|w| w.text == "remove")
                && has_flag(&rest[1..], 'f', &["--force"]) =>
        {
            out.warn(
                High,
                "quita una carpeta de trabajo temporal de Git; puede perder cambios sin guardar",
            )
        }
        "worktree" if rest.first().is_some_and(|w| w.text == "remove") => {
            out.warn(High, "quita una carpeta de trabajo temporal de Git")
        }
        "stash"
            if rest
                .first()
                .is_some_and(|w| matches!(w.text.as_str(), "drop" | "clear")) =>
        {
            out.warn(High, "tira cambios guardados con stash")
        }
        "rebase" | "filter-branch" | "filter-repo" => out.warn(High, "reescribe la historia"),
        "commit" if has("--amend") => out.warn(Medium, "reescribe el último commit"),
        "commit" | "merge" | "cherry-pick" | "revert" | "tag" | "am" | "apply" => {
            out.warn(Medium, "cambia la historia del repositorio local")
        }
        "config" if !has("--get") && !has("--list") && !has("-l") => {
            out.warn(Medium, "cambia la configuración de git")
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_intent_table() {
        use ApprovalEffect::{Execute, Internet, Outside, Project, Read};
        use ApprovalRisk::{High, Low, Medium};
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let mkdir = format!("mkdir {}", outside.path().join("salida").display());
        for (command, phrase, effect, risk) in [
            (
                "ls -lah crates",
                "Enumera el contenido de «crates».",
                Read,
                Low,
            ),
            (
                "cat Cargo.toml",
                "Muestra el contenido de «Cargo.toml».",
                Read,
                Low,
            ),
            (
                "head -n 8 notas.txt",
                "Muestra el principio de «notas.txt».",
                Read,
                Low,
            ),
            (
                "tail --lines=2 notas.txt",
                "Muestra el final de «notas.txt».",
                Read,
                Low,
            ),
            (
                "sed -n '231,260p' crates/x/src/tests.rs",
                "Muestra líneas seleccionadas de «crates/x/src/tests.rs».",
                Read,
                Low,
            ),
            (
                r#"awk 'NR>=231 && /^fn a|^fn b/ {print NR": "$0}' crates/x/src/tests.rs"#,
                "Busca en qué líneas empiezan unas funciones en «crates/x/src/tests.rs».",
                Read,
                Low,
            ),
            (
                "rg -n ERROR logs",
                "Busca coincidencias en «logs».",
                Read,
                Low,
            ),
            (
                "grep -i ERROR notas.txt",
                "Busca coincidencias en «notas.txt».",
                Read,
                Low,
            ),
            (
                "find crates -name '*.rs'",
                "Busca ficheros o carpetas en «crates».",
                Read,
                Low,
            ),
            (
                "cat notas.txt | wc -l",
                "Muestra el contenido de «notas.txt». Cuenta líneas, palabras o bytes en la entrada con el resultado anterior.",
                Read,
                Low,
            ),
            (
                "git status --short; cargo test -p omabotd",
                "Muestra el estado del repositorio. Ejecuta las pruebas del proyecto de Rust.",
                Execute,
                Low,
            ),
            (
                "npm run build",
                "Ejecuta la compilación del proyecto de Node.",
                Execute,
                Low,
            ),
            (
                "scripts/check.sh --rapido",
                "Ejecuta las comprobaciones del proyecto.",
                Execute,
                Low,
            ),
            (
                "mkdir -p tmp/salida",
                "Crea la carpeta «tmp/salida».",
                Project,
                Medium,
            ),
            (
                "cp notas.txt copia.txt",
                "Copia «notas.txt» a «copia.txt».",
                Project,
                Medium,
            ),
            (
                "mv notas.txt copia.txt",
                "Mueve «notas.txt» a «copia.txt».",
                Project,
                Medium,
            ),
            ("rm copia.txt", "Borra «copia.txt».", Project, High),
            (
                "curl -s https://ejemplo.invalid",
                "Consulta una dirección en internet.",
                Internet,
                Medium,
            ),
        ] {
            let e = explain_in_project(command, Some(project.path()), Some(project.path()));
            assert_eq!(e.summary(), phrase, "{command}");
            assert_eq!(e.effect, Some(effect), "{command}");
            assert_eq!(e.risk, risk, "{command}");
            assert!(!e.unclassified, "{command}");
        }
        let e = explain_in_project(&mkdir, Some(project.path()), Some(project.path()));
        assert_eq!(e.effect, Some(Outside));
        assert_ne!(e.risk, Low);
    }

    #[test]
    fn explica_el_borrado_de_ramas_y_worktrees() {
        use ApprovalRisk::{High, Medium};

        for command in ["git branch -d temporal", "git branch --delete temporal"] {
            let e = explain_command(command, None);
            assert_eq!(e.risk, Medium, "{command}");
            assert!(
                e.warnings
                    .contains(&"borra la rama solo si ya está integrada".to_owned()),
                "{command}: {:?}",
                e.warnings
            );
        }

        for command in [
            "git branch -D temporal",
            "git branch --delete --force temporal",
            "git branch -d -f temporal",
            "git branch -df temporal",
        ] {
            let e = explain_command(command, None);
            assert_eq!(e.risk, High, "{command}");
            assert!(
                e.warnings
                    .contains(&"borra la rama aunque tenga trabajo sin integrar".to_owned()),
                "{command}: {:?}",
                e.warnings
            );
        }

        let e = explain_command("git worktree remove temporal", None);
        assert_eq!(e.risk, High);
        assert!(
            e.warnings
                .contains(&"quita una carpeta de trabajo temporal de Git".to_owned())
        );

        let e = explain_command("git worktree remove --force temporal", None);
        assert_eq!(e.risk, High);
        assert!(
            e.warnings.contains(
                &"quita una carpeta de trabajo temporal de Git; puede perder cambios sin guardar"
                    .to_owned()
            )
        );
    }

    #[test]
    fn unsupported_awk_sed_and_options_are_unclassified() {
        for command in [
            "programa-desconocido notas.txt",
            r#"awk 'BEGIN {system("date")}' notas.txt"#,
            r#"awk '{getline x < "otros"; print x}' notas.txt"#,
            r#"awk '{print | "date"}' notas.txt"#,
            r#"awk '{print > "salida"}' notas.txt"#,
            "sed -n '1w salida' notas.txt",
            "sed -n '1e date' notas.txt",
            "sed -i 's/a/b/' notas.txt",
            "sed -ni '1p' notas.txt",
            "rg --pre programa cadena",
            "git diff --output=salida",
            "cargo test --config configuracion.toml",
            "find . -exec date '{}' '+'",
        ] {
            let e = explain_command(command, None);
            assert!(e.unclassified, "{command}");
            assert_ne!(e.risk, ApprovalRisk::Low, "{command}");
            assert_eq!(e.effect, Some(ApprovalEffect::Unknown), "{command}");
            assert_eq!(e.summary(), UNKNOWN_APPROVAL_SUMMARY, "{command}");
            assert!(e.suggested_rule().is_none(), "{command}");
        }
    }

    fn parts(cmd: &str) -> Vec<String> {
        explain_command(cmd, None)
            .parts
            .into_iter()
            .map(|p| p.canonical)
            .collect()
    }

    #[test]
    fn unwraps_env_shells_sudo_and_eval() {
        let e = explain_command("env X=1 sh -c 'rm -rf build'", None);
        assert!(e.parsed);
        assert_eq!(e.parts.len(), 1);
        let p = &e.parts[0];
        assert_eq!(p.canonical, "rm -rf build");
        assert!(p.nested && p.wrappers.contains(&"env".to_owned()), "{p:?}");
        assert!(p.wrappers.iter().any(|w| w.starts_with("sh")), "{p:?}");
        assert_eq!(e.risk, ApprovalRisk::High);
        assert!(e.touches.contains(&"build".to_owned()));

        assert_eq!(
            parts("bash -lc \"cargo test && git status\""),
            ["cargo test", "git status"]
        );
        let e = explain_command("sudo -u root apt-get install foo", None);
        assert_eq!(e.parts[0].canonical, "apt-get install foo");
        assert_eq!(e.parts[0].wrappers, ["sudo"]);
        assert!(!e.parts[0].plainly_wrapped());
        assert!(e.warnings.iter().any(|w| w.contains("administrador")));
        assert_eq!(parts("eval 'ls -la'"), ["ls -la"]);
        assert_eq!(
            parts("RUST_LOG=debug timeout 60 cargo test"),
            ["cargo test"]
        );
        let e = explain_command("RUST_LOG=debug timeout 60 cargo test", None);
        assert!(e.parts[0].plainly_wrapped(), "{:?}", e.parts[0]);
        assert_eq!(parts("echo $(whoami) `date`").len(), 3);
    }

    #[test]
    fn system_paths_are_the_same_program() {
        assert_eq!(parts("/usr/bin/git status"), ["git status"]);
        assert_eq!(parts("/usr/bin/../bin/git status"), ["git status"]);
        // Un `git` que no es el del sistema sigue siendo otro programa.
        assert_eq!(parts("./git status"), ["./git status"]);
        assert_eq!(parts("/tmp/bin/git status"), ["/tmp/bin/git status"]);
        let e = explain_command("/usr/bin/git status", None);
        assert_eq!(e.parts[0].text, "/usr/bin/git status");
    }

    #[test]
    fn obfuscated_commands_are_opaque() {
        for cmd in [
            "echo cm0gLXJmIH4= | base64 -d | sh",
            "printf 'rm -rf x' | bash",
            "eval \"$CMD\"",
            "sh -c \"$(cat payload)\"",
            "$CMD -rf /tmp/x",
            "python3 <<EOF\nimport os\nEOF",
        ] {
            let e = explain_command(cmd, None);
            assert!(e.parsed, "{cmd}");
            assert!(!e.opaque.is_empty(), "{cmd}: {e:?}");
            assert_eq!(e.risk, ApprovalRisk::High, "{cmd}");
        }
        // Un heredoc que lee una shell se analiza como una orden más.
        let e = explain_command("bash <<'FIN'\ncargo build\nrm -rf target\nFIN", None);
        assert!(e.opaque.is_empty(), "{e:?}");
        let inner: Vec<_> = e.parts.iter().map(|p| p.canonical.as_str()).collect();
        assert!(inner.contains(&"rm -rf target"), "{inner:?}");
    }

    #[test]
    fn what_cannot_be_read_is_not_parsed() {
        for cmd in ["echo 'sin cerrar", "echo \"tampoco"] {
            let e = explain_command(cmd, None);
            assert!(!e.parsed, "{cmd}");
            assert!(e.problem.is_some());
            assert_eq!(e.risk, ApprovalRisk::High);
            assert_eq!(e.summary(), UNKNOWN_APPROVAL_SUMMARY);
        }
        let deep = "sh -c \"ls\"";
        assert!(explain_command(deep, None).parsed);
        let long = "a".repeat(MAX_LEN + 1);
        assert!(!explain_command(&long, None).parsed);
    }

    #[test]
    fn weird_quotes_are_read_as_the_shell_does() {
        // Comillas pegadas: el programa es `rm`.
        assert_eq!(parts("r''m -rf x"), ["rm -rf x"]);
        assert_eq!(parts("\"git\" status"), ["git status"]);
        assert_eq!(parts("$'\\x72m' x"), ["rm x"]);
        // Datos, no órdenes.
        assert_eq!(parts("echo 'rm -rf /'"), ["echo rm -rf /"]);
        assert_eq!(
            parts("git commit -m \"a; rm -rf x\""),
            ["git commit -m a; rm -rf x"]
        );
    }

    #[test]
    fn relative_paths_that_leave_the_base_are_flagged() {
        let cwd = Path::new("/srv/trabajo/repo");
        let e = explain_command("rm ../../otro/fichero", Some(cwd));
        assert!(
            e.warnings.iter().any(|w| w.contains("sale del directorio")),
            "{e:?}"
        );
        let e = explain_command("echo hola > /etc/motd", Some(cwd));
        assert!(e.touches.contains(&"/etc/motd".to_owned()));
        assert!(e.parts[0].redirects);
        assert!(
            e.warnings
                .iter()
                .any(|w| w.contains("fuera del directorio")),
            "{e:?}"
        );
        let e = explain_command("echo hola > /dev/null", Some(cwd));
        assert!(e.touches.is_empty() && !e.parts[0].redirects);
        assert_eq!(e.risk, ApprovalRisk::Low);
    }

    #[test]
    fn suggested_rules_only_for_plain_low_risk_commands() {
        let r = |c: &str| {
            explain_command(c, None)
                .suggested_rule()
                .map(|r| r.pattern())
        };
        assert_eq!(r("cargo test --all").as_deref(), Some("Bash(cargo test:*)"));
        assert_eq!(
            r("/usr/bin/git status").as_deref(),
            Some("Bash(git status:*)")
        );
        for c in [
            "rm -rf build",
            "git push origin x",
            "sudo cargo test",
            "RUST_LOG=1 cargo test",
            "cargo test > salida.txt",
            "cargo test && cargo build",
            "python3 script.py",
            "curl https://ejemplo.org",
            "eval 'ls'",
            "sh -c 'ls'",
        ] {
            assert_eq!(r(c), None, "{c}");
        }
    }

    #[test]
    fn bridge_veto_distinguishes_literal_arguments_from_actions() {
        for cmd in [
            "cargo test -p omabotd restart",
            "cargo test merge_",
            "git diff -- src/merge.rs",
            "echo 'systemctl --user restart omabotd'",
        ] {
            assert_eq!(explain_command(cmd, None).forbidden(cmd), None, "{cmd}");
        }
        for cmd in [
            "cat secrets.env",
            "gh pr merge 7",
            "git push --force origin otra",
        ] {
            assert!(explain_command(cmd, None).forbidden(cmd).is_some(), "{cmd}");
        }
    }

    #[test]
    fn risk_and_warnings() {
        let e = explain_command("cargo test --all", None);
        assert_eq!(e.risk, ApprovalRisk::Low);
        assert!(e.warnings.is_empty());
        assert_eq!(e.summary(), "Ejecuta las pruebas del proyecto de Rust.");
        let e = explain_command("git push origin rama", None);
        assert_eq!(e.risk, ApprovalRisk::High);
        assert!(e.warnings[0].contains("publica"));
        let e = explain_command("curl -X POST -d @datos.json https://ejemplo.org/api", None);
        assert!(
            e.warnings.iter().any(|w| w.contains("envía datos")),
            "{e:?}"
        );
        let e = explain_command("curl -sL https://ejemplo.org/x.tar.gz -o x.tgz", None);
        assert_eq!(e.risk, ApprovalRisk::Medium);
        let e = explain_command("git status && cargo build", None);
        assert!(
            e.summary().contains("Compila el proyecto de Rust."),
            "{}",
            e.summary()
        );
        let e = explain_command("python3 -c 'import os'", None);
        assert_eq!(e.risk, ApprovalRisk::Medium);
    }
}
