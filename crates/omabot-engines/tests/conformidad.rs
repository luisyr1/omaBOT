//! Contrato común de los motores. Solo dobles sintéticos y HTTP de bucle local.
//!
//! Sin sesión ni `/run/user/<uid>`, los usuarios sin privilegios deben definir
//! `XDG_RUNTIME_DIR` con una carpeta privada que permita escribir y ejecutar.
//! La carpeta y sus antecesores deben estar libres de marcadores Git y de
//! permisos de escritura para el grupo u otros usuarios.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{collections::BTreeMap, io};

use omabot_engines::{
    AcpConfig, AcpEngine, BoxFuture, ClaudeCodeConfig, ClaudeCodeEngine, CodexAppConfig,
    CodexAppEngine, CodexConfig, CodexEngine, Engine, EngineError, EngineEvent, EngineStream,
    FakeEngine, GrokConfig, GrokEngine, McpServer, OpenAiCompatEngine, Turn,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PLAZO: Duration = Duration::from_secs(8);
const SESION: &str = "sesion-sintetica";
const DOBLE: &str = include_str!("fixtures/motor-doble.sh");

// La validación del ejecutable recorre sus antecesores, incluido cualquier .git.
fn engine_dir() -> TempDir {
    // El runner de CI corre como root sin sesión de usuario. Ni HOME ni
    // TMPDIR sirven de base: ambos pueden estar dentro de un repositorio.
    // SAFETY: geteuid no recibe argumentos ni toca memoria de Rust.
    let uid = unsafe { libc::geteuid() };
    let runtime = PathBuf::from(format!("/run/user/{uid}"));
    if uid == 0 {
        private_dir(Path::new("/run"))
    } else if runtime.is_dir() {
        private_dir(&runtime)
    } else {
        let base = std::env::var_os("XDG_RUNTIME_DIR").expect(
            "Sin sesión, define XDG_RUNTIME_DIR con una ruta privada y escribible. \
             Ni esa carpeta ni sus antecesores deben admitir escritura de grupo u otros \
             ni contener marcadores .git.",
        );
        private_dir(Path::new(&base))
    }
}

fn check_root(root: &Path) -> Result<(), PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    for parent in root.ancestors() {
        assert_eq!(parent.metadata().unwrap().permissions().mode() & 0o022, 0);
        let marker = parent.join(".git");
        match marker.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => panic!("No se pudo inspeccionar {}: {error}", marker.display()),
            Ok(_) => return Err(marker),
        }
    }
    Ok(())
}

fn private_dir(root: &Path) -> TempDir {
    use std::os::unix::fs::PermissionsExt;

    let root = root.canonicalize().unwrap();
    if let Err(marker) = check_root(&root) {
        panic!("Marcador Git rechazado: {}", marker.display());
    }
    tempfile::Builder::new()
        .prefix(".omabot-test-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(root)
        .unwrap()
}

#[test]
fn private_dir_rejects_dangling_git_marker() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let mut builder = tempfile::Builder::new();
    builder.permissions(std::fs::Permissions::from_mode(0o700));
    let parent = builder.tempdir().unwrap();
    let root = builder.tempdir_in(parent.path()).unwrap();
    let root = root.path().canonicalize().unwrap();
    let marker = root.join(".git");
    symlink("destino-inexistente", &marker).unwrap();
    assert_eq!(check_root(&root), Err(marker.clone()));

    // El marcador del padre no debe ocultar que se ha ignorado el enlace.
    std::fs::create_dir(parent.path().join(".git")).unwrap();
    assert_eq!(check_root(&root), Err(marker));
}

#[test]
fn engines_ignore_tmpdir_and_home_with_git_markers() {
    let tmp = engine_dir();
    let marker = tmp.path().join(".git");
    std::fs::create_dir(&marker).unwrap();
    let home = engine_dir();
    let home_marker = home.path().join(".git");
    std::fs::create_dir(&home_marker).unwrap();

    // Cambiar el entorno solo en el hijo para poder ejecutar las pruebas en paralelo.
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--skip",
            "engines_ignore_tmpdir_and_home_with_git_markers",
            "--test-threads=4",
        ])
        .env("TMPDIR", tmp.path())
        .env("HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(home_marker).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(marker).unwrap().count(), 0);
}

fn terminal(eventos: &[EngineEvent]) -> Result<&EngineEvent, &'static str> {
    let (ultimo, previos) = eventos.split_last().ok_or("flujo vacío")?;
    let es_final =
        |evento: &EngineEvent| matches!(evento, EngineEvent::Done { .. } | EngineEvent::Error(_));
    if previos.iter().any(es_final) || !es_final(ultimo) {
        return Err("el flujo no termina con exactamente un evento final");
    }
    if let EngineEvent::Done { text, .. } = ultimo {
        let deltas: String = previos
            .iter()
            .filter_map(|evento| match evento {
                EngineEvent::Delta(texto) => Some(texto.as_str()),
                _ => None,
            })
            .collect();
        if &deltas != text {
            return Err("Done no coincide con los deltas");
        }
    }
    Ok(ultimo)
}

fn turno(prompt: &str, cwd: Option<&Path>, sesion: Option<&str>) -> Turn {
    Turn {
        prompt: prompt.into(),
        cwd: cwd.map(Path::to_path_buf),
        env: cwd
            .map(|dir| ("HOME".into(), dir.to_str().unwrap().into()))
            .into_iter()
            .collect(),
        session_id: sesion.map(str::to_owned),
        ..Turn::default()
    }
}

async fn iniciar(motor: &dyn Engine, turno: Turn) -> EngineStream {
    timeout(PLAZO, motor.start(turno))
        .await
        .expect("el arranque no devolvió un flujo a tiempo")
        .expect("el motor no arrancó")
}

async fn recoger(motor: &dyn Engine, turno: Turn) -> Vec<EngineEvent> {
    let mut flujo = iniciar(motor, turno).await;
    timeout(PLAZO, async {
        let mut eventos = Vec::new();
        // Drenar hasta cerrar, no detenerse en el primer Done o Error.
        while let Some(evento) = flujo.next().await {
            eventos.push(evento);
        }
        eventos
    })
    .await
    .expect("el flujo no se cerró")
}

fn espera_exito(eventos: &[EngineEvent], texto: &str, sesion: &str) {
    assert_eq!(
        terminal(eventos),
        Ok(&EngineEvent::Done {
            text: texto.into(),
            session_id: Some(sesion.into()),
        }),
        "{eventos:?}"
    );
    assert!(eventos.iter().any(|evento| matches!(
        evento, EngineEvent::SessionStarted { session_id } if session_id == sesion
    )));
}

fn espera_error(eventos: &[EngineEvent]) {
    assert!(matches!(terminal(eventos), Ok(EngineEvent::Error(_))));
}

/// Un límite de uso de la suscripción termina en error, anunciado justo antes con
/// `UsageLimited` y la hora del reinicio (#39).
fn espera_limite(eventos: &[EngineEvent]) {
    espera_error(eventos);
    let previo = eventos.len().checked_sub(2).map(|i| &eventos[i]);
    assert!(
        matches!(
            previo,
            Some(EngineEvent::UsageLimited {
                resets_at_ms: Some(_),
                ..
            })
        ),
        "{eventos:?}"
    );
}

/// Escribe el doble ejecutable desde un `sh` aparte. Si lo escribiera este proceso, otro test
/// que hiciera `fork` a la vez heredaría el descriptor de escritura y el `exec` del doble
/// fallaría con ETXTBSY («Text file busy»).
fn crear_doble(dir: &Path, nombre: &str) -> PathBuf {
    escribir_doble(dir, nombre, DOBLE.as_bytes())
}

/// [`crear_doble`] con otro contenido.
fn escribir_doble(dir: &Path, nombre: &str, contenido: &[u8]) -> PathBuf {
    use std::io::Write;
    let ruta = dir.join(nombre);
    let mut hijo = std::process::Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
        .arg(&ruta)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("no se pudo lanzar sh");
    let mut entrada = hijo.stdin.take().expect("stdin con tubería");
    entrada
        .write_all(contenido)
        .expect("no se pudo escribir el doble");
    drop(entrada);
    assert!(
        hijo.wait().expect("sh").success(),
        "no se pudo preparar el doble"
    );
    ruta
}

async fn espera_pid(ruta: &Path) -> PathBuf {
    timeout(PLAZO, async {
        loop {
            match tokio::fs::read_to_string(ruta).await {
                Ok(pid) => {
                    if let Ok(pid) = pid.trim().parse::<u32>() {
                        break Path::new("/proc").join(pid.to_string());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("no se pudo leer el PID del doble: {error}"),
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("el doble no publicó su PID")
}

async fn cancelar_hijo(flujo: EngineStream, marca: &Path) {
    let proceso = espera_pid(marca).await;
    assert!(
        proceso.exists(),
        "el doble no estaba vivo antes de cancelar"
    );
    drop(flujo);
    timeout(PLAZO, async {
        while proceso.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("el proceso continuó vivo después de soltar el flujo");
}

async fn casos_cli(motor: &dyn Engine, dir: &Path) {
    let primero = recoger(motor, turno("normal", Some(dir), None)).await;
    espera_exito(&primero, "Hola", SESION);
    let Ok(EngineEvent::Done {
        session_id: Some(sesion),
        ..
    }) = terminal(&primero)
    else {
        panic!("el primer turno no entregó una sesión");
    };
    let reanudado = recoger(motor, turno("reanudar", Some(dir), Some(sesion))).await;
    espera_exito(&reanudado, "Seguimos", sesion);

    for prompt in ["error", "malformada"] {
        espera_error(&recoger(motor, turno(prompt, Some(dir), None)).await);
    }
    espera_exito(
        &recoger(motor, turno("duplicado", Some(dir), None)).await,
        "Hola",
        SESION,
    );
    espera_limite(&recoger(motor, turno("limite", Some(dir), None)).await);

    let flujo = iniciar(motor, turno("cancelar", Some(dir), None)).await;
    cancelar_hijo(flujo, &dir.join("pid")).await;
}

#[tokio::test]
async fn conformidad_claude() {
    let dir = engine_dir();
    let motor = ClaudeCodeEngine::new(ClaudeCodeConfig {
        program: crear_doble(dir.path(), "claude-doble"),
        ..ClaudeCodeConfig::default()
    });
    casos_cli(&motor, dir.path()).await;
}

#[tokio::test]
async fn conformidad_codex() {
    let dir = engine_dir();
    let motor = CodexEngine::new(CodexConfig {
        program: crear_doble(dir.path(), "codex-doble"),
        ..CodexConfig::default()
    });
    casos_cli(&motor, dir.path()).await;
}

/// Codex por app-server (#369), con su doble JSON-RPC. Cancelar manda `turn/interrupt`.
#[tokio::test]
async fn conformidad_codex_app() {
    let dir = engine_dir();
    let programa = escribir_doble(
        dir.path(),
        "codex-app-doble",
        include_bytes!("fixtures/codex-app-doble.sh"),
    );
    let motor = CodexAppEngine::new(CodexAppConfig {
        program: programa,
        ..CodexAppConfig::default()
    });
    let cwd = dir.path().canonicalize().unwrap();
    casos_cli(&motor, &cwd).await;
    assert!(
        cwd.join("interrumpido").exists(),
        "cancelar no usó turn/interrupt"
    );
}

#[tokio::test]
async fn conformidad_grok() {
    let dir = engine_dir();
    let motor = GrokEngine::new(GrokConfig {
        program: crear_doble(dir.path(), "grok-doble"),
        ..GrokConfig::default()
    });
    casos_cli(&motor, dir.path()).await;
}

fn fixture(nombre: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(nombre)
        .to_string_lossy()
        .into_owned()
}

/// Turno en un directorio propio (`caso`) con un puente de permisos sintético que responde
/// `decision` y deja en `llamada` lo que se le preguntó.
fn turno_acp(raiz: &Path, caso: &str, prompt: &str, decision: &str) -> (PathBuf, Turn) {
    let dir = raiz.join(caso);
    std::fs::create_dir(&dir).unwrap();
    let mut turno = turno(prompt, Some(&dir), None);
    turno.approval_server = Some(McpServer {
        name: "omabot".into(),
        command: "/bin/sh".into(),
        env: turno.env.clone(),
        args: vec![
            fixture("mcp-permisos.sh"),
            dir.join("llamada").to_string_lossy().into_owned(),
            decision.into(),
        ],
        permission_prompt_tool: Some("approval_prompt".into()),
        ..McpServer::default()
    });
    (dir, turno)
}

async fn espera_fichero(ruta: &Path) {
    timeout(PLAZO, async {
        // Con contenido: recién creado puede estar aún vacío.
        while std::fs::metadata(ruta).map_or(0, |m| m.len()) == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no apareció {}", ruta.display()));
}

/// Argumentos de cada llamada a `approval_prompt` que guardó el puente sintético.
fn argumentos(ruta: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(ruta)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .map(|v| v["params"]["arguments"].clone())
        .collect()
}

/// La pregunta abierta se retiró, y era esa.
async fn espera_retirada(dir: &Path) {
    espera_fichero(&dir.join("retirada")).await;
    let retirada = argumentos(&dir.join("retirada"));
    let pregunta = argumentos(&dir.join("llamada"));
    assert_eq!(retirada[0]["request_id"], pregunta[0]["request_id"]);
}

/// Lo propio de ACP (#189): permisos, cancelación, caídas y mensajes mal formados.
async fn casos_acp(motor: &dyn Engine, raiz: &Path) {
    // Permisos: (prompt, decisión del puente, texto final, ¿se llegó a preguntar?).
    for (prompt, decision, texto, pregunta) in [
        ("permiso", "allow", "Uno permitido", true),
        ("permiso", "deny", "Uno denegado", true),
        ("permiso", "cambiar", "Uno denegado", true),
        ("permiso", "ilegible", "Uno denegado", true),
        ("adelantado", "allow", "Antes permitido", true),
        ("sin-permitir", "allow", "denegado", true),
        ("repetidas", "allow", "denegado", true),
        ("sin-llamada", "allow", "denegado", false),
        ("sin-orden", "allow", "denegado", false),
        ("solo-titulo", "allow", "denegado", false),
        ("campo-nuevo", "allow", "denegado", false),
        ("ya-contada", "allow", "permitido", true),
        ("solo-ubicacion", "allow", "denegado", false),
        ("solo-diff", "allow", "denegado", false),
        ("orden-en-lista", "allow", "denegado", false),
        ("editar", "allow", "permitido", true),
        // El destino cambia mientras se decide: el permiso ya no vale.
        ("editar", "enlazar", "denegado", true),
        // El permiso llega cuando la petición ya está anulada: gana la retirada.
        ("carrera-entera", "tarde", "retirada", true),
        ("carrera-a-medias", "tarde", "retirada", true),
        ("pedir-otra-vez", "allow", "dos veces", true),
    ] {
        let caso = format!("{prompt}-{decision}");
        let (dir, turno) = turno_acp(raiz, &caso, prompt, decision);
        espera_exito(&recoger(motor, turno).await, texto, SESION);
        assert_eq!(dir.join("llamada").exists(), pregunta, "{caso}");
    }
    // Sin una opción de rechazo, el agente recibe la denegación y puede continuar el turno.
    for (prompt, pregunta) in [
        ("otra-sesion", false),
        ("sin-lista", false),
        ("sin-rechazo", true),
    ] {
        let (dir, turno) = turno_acp(raiz, prompt, prompt, "allow");
        espera_exito(&recoger(motor, turno).await, "denegado con motivo", SESION);
        assert!(!dir.join("cancelacion-confirmada").exists(), "{prompt}");
        assert_eq!(dir.join("llamada").exists(), pregunta, "{prompt}");
    }

    // Cada pregunta es una, con su identificador: una petición repetida no reutiliza la anterior.
    let preguntas = argumentos(&raiz.join("pedir-otra-vez-allow/todas"));
    assert_eq!(preguntas.len(), 2);
    assert_ne!(preguntas[0]["request_id"], preguntas[1]["request_id"]);
    // Una edición se pregunta con lo que cambia.
    let preguntas = argumentos(&raiz.join("editar-allow/todas"));
    assert_eq!(
        preguntas[0]["input"],
        json!({"file_path": raiz.join("editar-allow/sub/x"),
            "old_string": "antes", "new_string": "después"})
    );

    // La actividad sale entera, para que el daemon la redacte antes de recortarla.
    let (_, turno) = turno_acp(raiz, "actividad", "actividad-larga", "allow");
    let eventos = recoger(motor, turno).await;
    let marcador = "MARCADOR-FICTICIO-QUE-CRUZA-EL-CORTE";
    assert!(
        eventos
            .iter()
            .any(|e| matches!(e, EngineEvent::ToolUse { tool, detail }
            if tool == "Bash" && detail.ends_with(marcador))),
        "{eventos:?}"
    );
    assert!(
        eventos
            .iter()
            .any(|e| matches!(e, EngineEvent::ToolResult { tool, output, .. }
            if tool == "Bash" && output.ends_with(marcador))),
        "{eventos:?}"
    );

    // Una petición denegada sin preguntar se explica a la persona, con el título como lo que es.
    let (_, turno) = turno_acp(raiz, "aviso", "solo-titulo", "allow");
    let eventos = recoger(motor, turno).await;
    assert!(
        eventos.iter().any(
            |e| matches!(e, EngineEvent::Notice { kind, detail } if kind == "acp_permission_denied"
                && detail.contains("no trae la orden en los argumentos")
                && detail.contains("Descripción del agente, sin comprobar: «git status»"))
        ),
        "{eventos:?}"
    );

    // Lo que el agente retira, empieza o cambia mientras se pregunta se retira también en
    // omaBOT, y el turno sigue.
    for prompt in ["retirar-anular", "retirar-avanzar", "retirar-cambiar"] {
        let (dir, turno) = turno_acp(raiz, prompt, prompt, "esperar");
        espera_exito(&recoger(motor, turno).await, "retirada", SESION);
        espera_retirada(&dir).await;
    }
    let (dir, turno) = turno_acp(raiz, "mismo", "mismo-identificador", "allow");
    espera_error(&recoger(motor, turno).await);
    assert_eq!(argumentos(&dir.join("todas")).len(), 1);

    // Cancelar con una pregunta sin responder.
    let (dir, turno) = turno_acp(raiz, "cancelar-permiso", "permiso", "esperar");
    let flujo = iniciar(motor, turno).await;
    espera_fichero(&dir.join("llamada")).await;
    drop(flujo);
    espera_fichero(&dir.join("cancelacion-confirmada")).await;
    espera_retirada(&dir).await;

    // Caídas: a mitad del turno y con la pregunta sin responder, sin esperar a nadie.
    for prompt in ["caida", "permiso-abandonado"] {
        let (dir, turno) = turno_acp(raiz, prompt, prompt, "esperar");
        let eventos = recoger(motor, turno).await;
        assert!(
            matches!(terminal(&eventos), Ok(EngineEvent::Error(e))
                if e.contains("salida de error") && !e.contains("caída sintética")),
            "{prompt}: {eventos:?}"
        );
        assert_eq!(
            dir.join("retirada").exists(),
            prompt == "permiso-abandonado"
        );
    }

    // Lo que el agente cuenta de un fallo no sale, pero sí su clase.
    let (_, turno) = turno_acp(raiz, "indiscreto", "fallo-indiscreto", "allow");
    let eventos = recoger(motor, turno).await;
    let Ok(EngineEvent::Error(error)) = terminal(&eventos) else {
        panic!("{eventos:?}")
    };
    assert!(
        error.contains("código -32000") && error.contains("authentication failed"),
        "{error}"
    );
    let todo = format!("{eventos:?}");
    assert!(
        !todo.contains("sk-ficticia") && !todo.contains("/ruta/ficticia"),
        "{todo}"
    );

    for prompt in [
        "rpc-version",
        "rpc-lista",
        "rpc-id",
        "rpc-peticion",
        "rpc-vacia",
        "rpc-motivo",
        "rpc-enorme",
        "rpc-repetida",
    ] {
        let (dir, turno) = turno_acp(raiz, prompt, prompt, "allow");
        espera_error(&recoger(motor, turno).await);
        assert!(!dir.join("llamada").exists(), "{prompt}");
    }
}

#[tokio::test]
async fn conformidad_acp() {
    let dir = engine_dir();
    let raiz = dir.path().canonicalize().unwrap();
    let motor = AcpEngine::new("/bin/sh".into(), vec![fixture("acp-doble.sh")]).unwrap();
    casos_cli(&motor, &raiz).await;
    casos_acp(&motor, &raiz).await;
}

/// El preset de Hermes (#189) con el mismo doble: nunca un Hermes real.
#[tokio::test]
async fn conformidad_hermes() {
    let dir = engine_dir();
    let raiz = dir.path().canonicalize().unwrap();
    let motor = AcpEngine::from_config(
        omabot_engines::ENGINE_HERMES,
        AcpConfig {
            program: "/bin/sh".into(),
            args: vec![fixture("acp-doble.sh")],
            ..AcpConfig::default()
        },
    )
    .unwrap();
    assert_eq!(motor.name(), "hermes");
    casos_cli(&motor, &raiz).await;
    casos_acp(&motor, &raiz).await;
}

#[tokio::test]
async fn engine_processes_get_a_minimal_environment() {
    // Ejecutar el mismo test en un proceso con entorno sintético evita mutar el
    // entorno global mientras otros tests lanzan procesos, y no usa cuentas reales.
    const CHILD: &str = "OMABOT_TEST_ENTORNO_HIJO";
    const TOKEN: &str = concat!("GITHUB_", "TOKEN");
    const SSH: &str = "SSH_AUTH_SOCK";
    const AUTH_CLAUDE: &str = concat!("ANTHROPIC_", "API_KEY");
    const AUTH_CODEX: &str = concat!("CODEX_", "API_KEY");
    const AUTH_GROK: &str = concat!("XAI_", "API_KEY");
    const CLAUDE_DIR: &str = "CLAUDE_CONFIG_DIR";
    const CODEX_DIR: &str = "CODEX_HOME";
    const GROK_DIR: &str = "GROK_HOME";
    const SERVICE_PATH: &str = "/usr/bin:/bin";
    const COMMON: &[(&str, &str)] = &[
        ("HOME", "/var/empty"),
        ("LANG", "C"),
        ("LC_TIME", "C"),
        ("TERM", "dumb"),
        ("XDG_CONFIG_HOME", "/var/empty/config"),
    ];
    if std::env::var_os(CHILD).is_none() {
        // El hijo tiene un HOME ficticio. El padre conserva y limpia el directorio.
        let parent_temp = engine_dir();
        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "engine_processes_get_a_minimal_environment"])
            .env_clear()
            .env("PATH", SERVICE_PATH)
            .env("TMPDIR", parent_temp.path())
            .envs(COMMON.iter().copied())
            .envs([
                (CHILD, "1"),
                (TOKEN, "secreto-ficticio-del-daemon"),
                ("OMABOT_GIT_USERNAME", "bot-ficticio"),
                ("OMABOT_GIT_PASSWORD", "clave-ficticia-de-askpass"),
                (SSH, "/var/empty/agente.sock"),
                (AUTH_CLAUDE, "clave-ficticia-claude"),
                (AUTH_CODEX, "clave-ficticia-codex"),
                (AUTH_GROK, "clave-ficticia-grok"),
                (CLAUDE_DIR, "/var/empty/claude"),
                (CODEX_DIR, "/var/empty/codex"),
                (GROK_DIR, "/var/empty/grok"),
                ("OMABOT_GROK_ENV", " , SSH_AUTH_SOCK , "),
                ("OMABOT_HERMES_ENV", "SSH_AUTH_SOCK"),
                ("OMABOT_HERMES_COMMAND", "/bin/sh"),
                ("XDG_VARIABLE_NO_PERMITIDA", "no debe pasar"),
                ("LC_VARIABLE_NO_PERMITIDA", "no debe pasar"),
            ])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "falló la prueba con entorno sintético: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let dir = private_dir(&std::env::temp_dir());
    let root = dir.path().to_path_buf();
    let acp = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/acp-doble.sh");
    let acp_args = vec![acp.to_str().unwrap().into()];
    let mut hermes = AcpConfig::hermes();
    hermes.args = acp_args.clone();
    let engines: Vec<Box<dyn Engine>> = vec![
        Box::new(ClaudeCodeEngine::new(ClaudeCodeConfig {
            program: crear_doble(&root, "claude-doble"),
            config_dir: Some("/var/empty/claude-bot".into()),
            ..ClaudeCodeConfig::default()
        })),
        Box::new(CodexEngine::new(CodexConfig {
            program: crear_doble(&root, "codex-doble"),
            ..CodexConfig::default()
        })),
        Box::new(CodexAppEngine::new(CodexAppConfig {
            program: escribir_doble(
                &root,
                "codex-app-doble",
                include_bytes!("fixtures/codex-app-doble.sh"),
            ),
            home: Some("/var/empty/codex-bot".into()),
            ..CodexAppConfig::default()
        })),
        Box::new(GrokEngine::new(GrokConfig {
            program: crear_doble(&root, "grok-doble"),
            ..GrokConfig::default()
        })),
        Box::new(AcpEngine::new("/bin/sh".into(), acp_args).unwrap()),
        Box::new(AcpEngine::from_config(omabot_engines::ENGINE_HERMES, hermes).unwrap()),
    ];
    // En sistemas con usrmerge, /bin es un alias de /usr/bin. El motor recibe
    // las rutas canónicas en orden y sin repetir ese directorio.
    let mut expected_dirs = Vec::new();
    for path in std::env::split_paths(SERVICE_PATH) {
        let real = path.canonicalize().unwrap();
        if !expected_dirs.contains(&real) {
            expected_dirs.push(real);
        }
    }
    let expected_path = std::env::join_paths(expected_dirs).unwrap();
    for engine in engines {
        let name = engine.name();
        let cwd = root.join(name);
        std::fs::create_dir(&cwd).unwrap();
        let mut turn = turno("normal", Some(&cwd), None);
        turn.env = [
            ("OMABOT_TEST_DUMP_ENV", "1"),
            ("OMABOT_PROCESS_TAG", "etiqueta-ficticia"),
            ("TMPDIR", "/var/empty/turno"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .into();
        espera_exito(&recoger(engine.as_ref(), turn).await, "Hola", SESION);
        let dump = std::fs::read_to_string(cwd.join("entorno")).unwrap();
        let vars: BTreeMap<_, _> = dump.split('\0').filter_map(|s| s.split_once('=')).collect();
        assert_eq!(
            vars.get("PATH").copied(),
            expected_path.to_str(),
            "{name}: PATH"
        );
        for (key, value) in COMMON.iter().copied().chain([
            ("OMABOT_PROCESS_TAG", "etiqueta-ficticia"),
            ("TMPDIR", "/var/empty/turno"),
        ]) {
            assert_eq!(vars.get(key).copied(), Some(value), "{name}: {key}");
        }
        for key in [
            CHILD,
            TOKEN,
            "OMABOT_GIT_USERNAME",
            "OMABOT_GIT_PASSWORD",
            "XDG_VARIABLE_NO_PERMITIDA",
            "LC_VARIABLE_NO_PERMITIDA",
        ] {
            assert!(!vars.contains_key(key), "{name} heredó {key}");
        }
        assert_eq!(
            vars.get(SSH).copied(),
            matches!(name, "grok" | "hermes").then_some("/var/empty/agente.sock"),
            "{name}: {SSH}"
        );
        for (key, value) in [
            (
                AUTH_CLAUDE,
                (name == "claude").then_some("clave-ficticia-claude"),
            ),
            (
                AUTH_CODEX,
                matches!(name, "codex" | "codex-app").then_some("clave-ficticia-codex"),
            ),
            (AUTH_GROK, (name == "grok").then_some("clave-ficticia-grok")),
            (
                CLAUDE_DIR,
                (name == "claude").then_some("/var/empty/claude-bot"),
            ),
            (
                CODEX_DIR,
                match name {
                    "codex" => Some("/var/empty/codex"),
                    "codex-app" => Some("/var/empty/codex-bot"),
                    _ => None,
                },
            ),
            (GROK_DIR, (name == "grok").then_some("/var/empty/grok")),
        ] {
            assert_eq!(vars.get(key).copied(), value, "{name}: {key}");
        }
        assert_eq!(
            std::fs::read_to_string(cwd.join("directorio"))
                .unwrap()
                .trim_end(),
            cwd.to_str().unwrap(),
            "{name}"
        );
    }
}

#[tokio::test]
async fn conformidad_fake() {
    let motor = FakeEngine::new();
    let normal = recoger(&motor, turno("normal", None, Some(SESION))).await;
    espera_exito(&normal, &FakeEngine::reply_for("normal"), SESION);
    let reanudado = recoger(&motor, turno("reanudar", None, Some(SESION))).await;
    espera_exito(&reanudado, &FakeEngine::reply_for("reanudar"), SESION);
    espera_error(&recoger(&motor, turno("/fail sintético", None, None)).await);

    let dir = engine_dir();
    let marca = dir.path().join("pid");
    let flujo = iniciar(
        &motor,
        Turn {
            prompt: "/tool doble".into(),
            mcp_servers: vec![McpServer {
                command: crear_doble(dir.path(), "mcp-doble"),
                env: vec![("HOME".into(), dir.path().to_str().unwrap().into())],
                args: vec![marca.to_string_lossy().into_owned()],
                ..McpServer::default()
            }],
            ..Turn::default()
        },
    )
    .await;
    cancelar_hijo(flujo, &marca).await;
}

const SSE: &str =
    "data: {\"choices\":[{\"delta\":{\"content\":\"Hola\"}}]}\n\ndata: [DONE]\n\ndata: [DONE]\n\n";

async fn respuesta_api(
    servidor: &MockServer,
    mensajes: serde_json::Value,
    respuesta: ResponseTemplate,
) {
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_json(json!({
            "model":"modelo-sintetico", "stream":true, "stream_options":{"include_usage":true}, "messages":mensajes
        })))
        .respond_with(respuesta)
        .expect(1)
        .mount(servidor)
        .await;
}

fn sse(cuerpo: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(cuerpo, "text/event-stream")
}

#[tokio::test]
async fn conformidad_api_sse() {
    let servidor = MockServer::start().await;
    let motor = OpenAiCompatEngine::new(&servidor.uri(), "modelo-sintetico", None).unwrap();

    respuesta_api(
        &servidor,
        json!([{"role":"user","content":"normal"}]),
        sse(SSE),
    )
    .await;
    let normal = recoger(&motor, turno("normal", None, None)).await;
    let Ok(EngineEvent::Done {
        session_id: Some(sesion),
        ..
    }) = terminal(&normal)
    else {
        panic!("la API no confirmó la primera sesión");
    };
    espera_exito(&normal, "Hola", sesion);
    respuesta_api(
        &servidor,
        json!([
            {"role":"user","content":"normal"},
            {"role":"assistant","content":"Hola"},
            {"role":"user","content":"reanudar"}
        ]),
        sse(SSE),
    )
    .await;
    espera_exito(
        &recoger(&motor, turno("reanudar", None, Some(sesion))).await,
        "Hola",
        sesion,
    );

    respuesta_api(
        &servidor,
        json!([{"role":"user","content":"limite"}]),
        ResponseTemplate::new(429)
            .insert_header("Retry-After", "3600")
            .set_body_json(json!({"error":{"code":"insufficient_quota"}})),
    )
    .await;
    espera_limite(&recoger(&motor, turno("limite", None, None)).await);

    for (prompt, respuesta) in [
        ("error", ResponseTemplate::new(500)),
        ("malformada", sse("data: }\n\n")),
    ] {
        respuesta_api(
            &servidor,
            json!([{"role":"user","content":prompt}]),
            respuesta,
        )
        .await;
        espera_error(&recoger(&motor, turno(prompt, None, None)).await);
    }
}

#[tokio::test]
async fn cancelar_api_libera_la_sesion_y_no_guarda_el_prompt() {
    let servidor = MockServer::start().await;
    let motor = OpenAiCompatEngine::new(&servidor.uri(), "modelo-sintetico", None).unwrap();
    respuesta_api(
        &servidor,
        json!([{"role":"user","content":"cancelar"}]),
        sse(SSE).set_delay(Duration::from_secs(30)),
    )
    .await;
    respuesta_api(
        &servidor,
        json!([{"role":"user","content":"despues"}]),
        sse(SSE),
    )
    .await;
    let flujo = iniciar(&motor, turno("cancelar", None, Some(SESION))).await;
    timeout(PLAZO, async {
        loop {
            if servidor
                .received_requests()
                .await
                .is_some_and(|peticiones| !peticiones.is_empty())
            {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("la API de prueba no recibió el turno que se quiere cancelar");
    drop(flujo);
    // El servidor retrasa el turno anterior más que PLAZO. Un turno que no se
    // canceló aún retendría la sesión y nunca completaría a tiempo.
    espera_exito(
        &recoger(&motor, turno("despues", None, Some(SESION))).await,
        "Hola",
        SESION,
    );
}

struct DobleTerminal;

impl Engine for DobleTerminal {
    fn name(&self) -> &'static str {
        "doble-terminal"
    }

    fn start(&self, _: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        Box::pin(async {
            let (tx, flujo) = EngineStream::channel();
            let finalizado = EngineEvent::Done {
                text: String::new(),
                session_id: None,
            };
            tx.try_send(finalizado.clone()).unwrap();
            tx.try_send(finalizado).unwrap();
            Ok(flujo)
        })
    }
}

#[tokio::test]
async fn la_suite_rechaza_un_motor_con_dos_done() {
    let eventos = recoger(&DobleTerminal, Turn::default()).await;
    assert_eq!(
        terminal(&eventos),
        Err("el flujo no termina con exactamente un evento final"),
    );
}
