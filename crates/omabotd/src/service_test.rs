//! Pruebas dentro del servicio (#1648): repiten una prueba en una unidad transitoria con las
//! directivas de aislamiento de `packaging/systemd/omabotd.service`.
//!
//! Sin gestor de usuario se omiten, salvo con `OMABOT_REQUIRE_SERVICE_TEST=1`.

use std::{
    path::PathBuf,
    process::{Command, Stdio},
};

const UNIT: &str = include_str!("../../../packaging/systemd/omabotd.service");
/// Las directivas de aislamiento de la unidad.
const DIRECTIVES: &[&str] = &[
    "NoNewPrivileges=",
    "PrivateTmp=",
    "ProtectSystem=",
    "ReadWritePaths=",
    "RestrictAddressFamilies=",
    "RestrictRealtime=",
    "SystemCallFilter=",
    "SystemCallErrorNumber=",
];

pub(crate) fn systemctl(args: &[&str]) -> Option<String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Carpeta que se ve igual dentro y fuera: `PrivateTmp` escondería una de `/tmp`. `None` si aquí
/// no hay un gestor de usuario con el que probar.
pub(crate) fn shared_dir() -> Option<tempfile::TempDir> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    if let Some(runtime) = runtime.filter(|_| systemctl(&["show", "--property=Version"]).is_some())
    {
        return Some(
            tempfile::Builder::new()
                .prefix("ob-servicio-")
                .tempdir_in(runtime)
                .unwrap(),
        );
    }
    assert!(
        std::env::var_os("OMABOT_REQUIRE_SERVICE_TEST").is_none(),
        "falta el gestor de usuario"
    );
    eprintln!("OMITIDA: sin gestor de usuario");
    None
}

/// Ejecuta la prueba `name`, marcada con `ignore`, dentro del servicio, con `env` y con más
/// propiedades de la unidad si hacen falta.
pub(crate) fn run(name: &str, env: &[(&str, &str)], properties: &[String]) {
    let home = std::env::var("HOME").unwrap();
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap();
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--quiet", "--collect", "--pipe", "--wait"]);
    for line in UNIT
        .lines()
        .filter(|line| DIRECTIVES.iter().any(|name| line.starts_with(name)))
    {
        let line = line.replace("%h", &home).replace("%t", &runtime);
        command.args(["-p", &line]);
    }
    for property in properties {
        command.args(["-p", property]);
    }
    for (key, value) in env {
        command.arg(format!("--setenv={key}={value}"));
    }
    let output = command
        .arg("--setenv=OB_EN_SERVICIO=1")
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--ignored"])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}"
    );
}

/// ¿Corre esta prueba dentro del servicio? A mano, con `--ignored`, no.
pub(crate) fn inside() -> bool {
    std::env::var_os("OB_EN_SERVICIO").is_some()
}
