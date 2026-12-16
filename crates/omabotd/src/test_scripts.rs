//! Guiones ejecutables que usan los tests como dobles de programas externos.

/// Escribe un guion ejecutable desde un `sh` aparte. Si lo escribiera este proceso, otro test
/// que hiciera `fork` a la vez heredaría el descriptor de escritura y el `exec` del guion
/// fallaría con ETXTBSY («Text file busy»).
pub(crate) fn write_executable(path: &std::path::Path, body: &str) {
    use std::io::Write;
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(body.as_bytes()).unwrap();
    drop(stdin);
    assert!(
        child.wait().unwrap().success(),
        "no se pudo escribir el guion"
    );
}
