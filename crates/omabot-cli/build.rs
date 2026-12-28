use std::process::Command;

fn revision() -> Option<String> {
    // Cargo ejecuta el script desde el paquete actual, incluso si reutiliza
    // el ejecutable de otro worktree. No buscar Git en repositorios padres.
    let output = Command::new("git")
        .env_remove("GIT_COMMON_DIR")
        .args([
            "--git-dir=../../.git",
            "rev-parse",
            "--verify",
            "HEAD^{commit}",
        ])
        .output()
        .ok()?;
    output.status.success().then_some(())?;
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

fn main() {
    // Con un destino compartido, Cargo puede vigilar las referencias del
    // árbol anterior. Una ruta siempre ausente fuerza a consultar cada vez
    // el HEAD actual y también detecta si Git vuelve a estar disponible.
    println!("cargo:rerun-if-changed=always-check-revision");
    let sha = revision()
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or_default();
    println!("cargo:rustc-env=OMABOT_BUILD_SHA={sha}");
}
