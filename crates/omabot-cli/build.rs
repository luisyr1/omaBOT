use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn revision() -> Option<String> {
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

fn collect(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        // El manifiesto de Vite solo sirve al compilar.
        if dir == root && kind.is_dir() && entry.file_name() == ".vite" {
            continue;
        }
        // Ningún otro nombre oculto, como .git, debe acabar en el programa.
        if entry.file_name().to_string_lossy().starts_with('.') {
            return Err(std::io::Error::other(format!(
                "entrada oculta: {}",
                entry.path().display()
            )));
        }
        if kind.is_dir() {
            collect(root, &entry.path(), files)?;
        } else if kind.is_file() {
            files.push(entry.path().strip_prefix(root).unwrap().to_owned());
        } else {
            return Err(std::io::Error::other(format!(
                "entrada no regular: {}",
                entry.path().display()
            )));
        }
    }
    Ok(())
}

fn main() {
    // Fuerza la consulta del HEAD también con un destino compartido entre worktrees.
    println!("cargo:rerun-if-changed=always-check-revision");
    let sha = revision()
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or_default();
    println!("cargo:rustc-env=OMABOT_BUILD_SHA={sha}");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/dist-web");
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-env-changed=OMABOT_REQUIRE_WEB");
    let mut files = Vec::new();
    if fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir())
        && fs::symlink_metadata(root.join("index.html")).is_ok_and(|m| m.is_file() && m.len() > 0)
    {
        collect(&root, &root, &mut files).expect("No se pudo leer la interfaz web");
    } else if env::var_os("OMABOT_REQUIRE_WEB").as_deref() == Some(std::ffi::OsStr::new("1")) {
        panic!("Falta apps/desktop/dist-web/index.html o está vacío");
    }
    files.sort();
    let mut output = String::from("static EMBEDDED_WEB: &[(&str, &[u8])] = &[\n");
    for file in files {
        let relative = file.to_str().expect("Ruta web no UTF-8").replace('\\', "/");
        let absolute = root.join(&file);
        output.push_str(&format!(
            "({relative:?}, include_bytes!({:?})),\n",
            absolute.to_str().expect("Ruta web no UTF-8")
        ));
    }
    output.push_str("];\n");
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("web_assets.rs"),
        output,
    )
    .expect("No se pudo generar la tabla web");
}
