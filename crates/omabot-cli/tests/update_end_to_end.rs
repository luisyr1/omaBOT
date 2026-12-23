//! CLI y reinstalador con Git, compiladores, instalador y daemon ficticios.
#[path = "../src/update/mod.rs"]
pub mod update;
use update::{build, install};

use install::Stage::{Installing, Restarting, Waiting};
use omabot_proto::update::{UPDATE_CAPABILITY, UpdateAction, UpdateRequest};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const URL: &str = "https://example.invalid/repo.git";

#[test]
fn consent_precedes_lookup_and_failures_are_profile_specific() {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for (profile, config) in [
        ("a", format!("[updates]\nurl='{URL}'")),
        ("b", "[updates]\nchannel='invalid'".into()),
    ] {
        let dir = root.join(format!("omabot-{profile}"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("config.toml"), config).unwrap();
    }
    let run = |profile: &str, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_omabot"))
            .env_clear()
            .current_dir(&root)
            .env("HOME", &root)
            .env("PATH", &root)
            .env("XDG_CONFIG_HOME", &root)
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_RUNTIME_DIR", &root)
            // source fija su propio PATH. Cortar antes de invocar Git.
            .env("XDG_CACHE_HOME", "relative")
            .args(["--profile", profile, "actualizar", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stderr.is_empty());
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["schema"], 1);
        assert_eq!(result["type"], "result");
        assert_eq!(result["can_install"], false);
        result
    };
    for (profile, status) in [("a", "source_error"), ("b", "config_error")] {
        let confirm = |sha: &str| {
            run(
                profile,
                &[
                    "--si",
                    "--canal",
                    "development",
                    "--url",
                    URL,
                    "--rama",
                    "main",
                    "--sha",
                    sha,
                ],
            )
        };
        assert_eq!(run(profile, &["--si"])["status"], "consent_required");
        assert_eq!(confirm(&SHA[..39])["status"], "consent_required");
        assert_eq!(run(profile, &["--comprobar"])["status"], status);
        assert_eq!(confirm(SHA)["status"], status);
    }
}

fn executable(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn fixtures(root: &Path) {
    for dir in ["tools", "tree/apps/desktop", "inputs", ".local/bin"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for name in build::EXECUTABLES {
        executable(
            &root.join(".local/bin").join(name),
            &format!("echo '{name} 0.9.0'"),
        );
    }
    let inputs = root.join("inputs");
    executable(
        &inputs.join("omabot"),
        &format!("echo 'omabot 1.0.0 ({SHA})'"),
    );
    executable(&inputs.join("omabotd"), "echo 'omabotd 1.0.0'");
    executable(&inputs.join("omabot-desktop"), "exit 1");
    let tools = root.join("tools");
    executable(&tools.join("npm"), "exit 0");
    executable(&tools.join("timeout"), "exec /usr/bin/timeout \"$@\"");
    executable(
        &tools.join("cargo"),
        r#"/bin/cp -r "$HOME/inputs" "$CARGO_BUILD_BUILD_DIR/release""#,
    );
    executable(
        &tools.join("git"),
        &format!(
            r#"
[ "$1 $2 $3" = "--no-replace-objects cat-file blob" ]
case "$4" in
    {SHA}:scripts/install.sh) /bin/cat installer ;;
    {SHA}:*) echo recurso ;;
    *) exit 1 ;;
esac"#
        ),
    );
    // La recuperación pertenece al instalador. El doble permite detectar
    // una segunda entrega, una parada sin permiso o un éxito prematuro.
    fs::write(
        root.join("tree/installer"),
        r#"
set -eu
[ "$1" = --paquete-cli ]
if [ "$2" = --verificar-servicio ]; then
    [ "$#" -eq 5 ]
    [ "$3" = "$HOME/data" ]
    [ "$4" = "$HOME/socket" ]
    [ "$5" = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" ]
    echo verify >> "$HOME/log"
    exit 0
fi
[ "$2" = --yes ]
echo install >> "$HOME/log"
printf '?' >&0 || exit 1
read -r answer
[ "$answer" = ready ]
echo stop >> "$HOME/log"
bin="$HOME/.local/bin"
/bin/cp -r "$bin" "$HOME/backup"
/bin/cp omabot omabotd omabot-desktop "$bin/"
echo start >> "$HOME/log"
if [ -f "$HOME/fail" ]; then
    /bin/cp "$HOME/backup/"* "$bin/"
    echo restore >> "$HOME/log"
    exit 1
fi
"#,
    )
    .unwrap();
}

fn candidate(root: &Path) -> build::Candidate {
    fixtures(root);
    let tools = root.join("tools");
    build::prepare_candidate_in(
        &root.join("tree"),
        "1.0.0",
        SHA,
        tools.as_os_str(),
        root.as_os_str(),
    )
    .unwrap()
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Cancel,
    CancelCli,
    Success,
    Failure,
}

fn daemon(root: &Path, socket: fs::File, case: Case) {
    use UpdateAction::{CancelUpdate, PrepareUpdate, QueryUpdate};
    let mut lines = BufReader::new(&socket).lines();
    let mut receive =
        || -> Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
    let send = |msg: &Value, reply: Value| {
        let response = json!({"kind":"reply","id":msg["id"],"reply":reply});
        writeln!(&socket, "{response}").unwrap();
    };
    let hello = receive();
    assert_eq!(hello["req"]["type"], "hello");
    send(
        &hello,
        json!({"type":"hello","protocol_version":omabot_proto::PROTOCOL_VERSION,
            "daemon_version":"0.9.0","capabilities":[UPDATE_CAPABILITY]}),
    );
    let mut actions = vec![PrepareUpdate, PrepareUpdate, PrepareUpdate];
    if !matches!(case, Case::Cancel | Case::CancelCli) {
        actions.push(QueryUpdate);
    }
    actions.push(CancelUpdate);
    let mut operation = None;
    for (index, action) in actions.into_iter().enumerate() {
        let msg = receive();
        let req: UpdateRequest = serde_json::from_value(msg["req"].clone()).unwrap();
        assert_eq!(req.action, action);
        assert_eq!(*operation.get_or_insert(req.operation_id), req.operation_id);
        if index == 2 && case == Case::Cancel {
            fs::remove_file(root.join("waiting")).unwrap();
        }
        if index == 2 && case == Case::CancelCli {
            let record: Value = serde_json::from_slice(
                &fs::read(root.join("state/omabot/updates/result.json")).unwrap(),
            )
            .unwrap();
            let id = record["operation_id"].as_str().unwrap();
            assert_eq!(cli(&["--resultado", id], 1)["status"], "busy");
            assert_eq!(cli(&["--cancelar", id], 0)["status"], "cancel_requested");
        }
        let state = match action {
            PrepareUpdate if index == 0 => "waiting",
            CancelUpdate => "cancelled",
            _ => "ready",
        };
        send(
            &msg,
            json!({"type":"update_status","operation_id":req.operation_id,"state":state}),
        );
    }
}

fn scenario(case: Case, expected: &[install::Stage], log: &str) {
    let tmp = tempfile::tempdir_in(".").unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let candidate = candidate(&root);
    let expected_dir = match case {
        Case::Success => root.join("inputs"),
        _ => root.join(".local/bin"),
    };
    let files = build::EXECUTABLES.map(|name| (name, fs::read(expected_dir.join(name)).unwrap()));
    if case == Case::Failure {
        fs::write(root.join("fail"), "").unwrap();
    }
    let tools = root.join("tools");
    let profile = install::Profile {
        home: &root,
        path: tools.as_os_str(),
        runtime: &root,
        data: &root.join("data"),
        socket: &root.join("socket"),
        id: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    };
    let (client, server) = UnixStream::pair().unwrap();
    let client = fs::File::from(OwnedFd::from(client));
    let server = fs::File::from(OwnedFd::from(server));
    let marker = root.join("waiting");
    let mut stages = Vec::new();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| daemon(&root, server, case));
        install::reinstall_observed(
            candidate,
            &profile,
            || fs::metadata(&marker).map(|_| ()),
            || fs::remove_file(&marker),
            |stage| {
                if stage == Waiting {
                    fs::File::create_new(&marker).unwrap();
                }
                stages.push(stage);
            },
            |path| {
                assert_eq!(path, root.join("socket"));
                Ok(client)
            },
            Command::spawn,
        )
    });
    match case {
        Case::Success => result.unwrap(),
        Case::CancelCli => unreachable!(),
        Case::Cancel => assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::NotFound),
        Case::Failure => assert_eq!(
            result.unwrap_err().to_string(),
            "Falló la reinstalación de omaBOT"
        ),
    }
    assert_eq!(stages, expected);
    assert_eq!(fs::read_to_string(root.join("log")).unwrap(), log);
    assert!(!marker.exists());
    for (name, bytes) in files {
        assert_eq!(fs::read(root.join(".local/bin").join(name)).unwrap(), bytes);
    }
}

#[test]
fn late_cancellation_after_waiting_never_stops() {
    scenario(Case::Cancel, &[Waiting], "verify\ninstall\n");
}

#[test]
fn successful_handoff_restarts_once() {
    scenario(
        Case::Success,
        &[Waiting, Installing, Restarting],
        "verify\ninstall\nstop\nstart\nverify\n",
    );
}

#[test]
fn failed_start_restores_all_three_files_before_returning() {
    scenario(
        Case::Failure,
        &[Waiting, Installing],
        "verify\ninstall\nstop\nstart\nrestore\n",
    );
}

fn cli(args: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["actualizar", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn cli_to_installer() {
    // Aislar el entorno y los descriptores de la CLI en un proceso por caso.
    if let Ok(case) = std::env::var("OMABOT_CLI_TEST_CASE") {
        return isolated_install(&case);
    }
    for case in ["installed", "cancelled", "install_error"] {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let root = tmp.path();
        fixtures(root);
        fs::create_dir(root.join("omabot")).unwrap();
        fs::write(
            root.join("omabot/config.toml"),
            format!("[updates]\nurl='{URL}'"),
        )
        .unwrap();
        // Como lo deja el instalador completo: sin la unidad no se ofrece actualizar (#1631).
        fs::create_dir_all(root.join("systemd/user")).unwrap();
        fs::write(
            root.join("systemd/user/omabotd.service"),
            "[Service]\nEnvironment=OMABOT_INSTALLATION_ID=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n",
        )
        .unwrap();
        assert!(
            omabot_proto::ownership::create_for_installation(
                &root.join("data"),
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".parse().unwrap(),
            )
            .unwrap()
        );
        executable(
            &root.join("source-git"),
            &format!(
                r#"
shift 4
case "$1" in
    init|check-ref-format|ls-tree) ;;
    fetch) [ "$6" = "{URL}" ]; [ "$7" = refs/heads/main ] || [ "$7" = "{SHA}" ] ;;
    rev-parse) echo {SHA} ;;
    cat-file) echo "[workspace.package]"; echo "version='1.0.0'" ;;
    checkout) [ "$2" = --detach ]; [ "$3" = "{SHA}" ]; /bin/cp -r "$(dirname "$0")/tree/." . ;;
    *) exit 1 ;;
esac"#
            ),
        );
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli_to_installer", "--nocapture"])
            .env_clear()
            .current_dir(root)
            .env("OMABOT_CLI_TEST_CASE", case)
            .env("HOME", root)
            .env("PATH", root.join("tools"))
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_RUNTIME_DIR", root)
            .env("OMABOT_DATA_DIR", root.join("data"))
            .env("OMABOT_SOCKET", root.join("socket"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let events: Vec<Value> = stdout
            .lines()
            .filter(|l| l.starts_with('{'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(events[0]["candidate"]["sha"], SHA);
        let result = events.last().unwrap();
        assert_eq!(result["status"], case);
        let recovered = Command::new(env!("CARGO_BIN_EXE_omabot"))
            .env_clear()
            .env("HOME", root)
            .env("XDG_STATE_HOME", root.join("state"))
            .args([
                "actualizar",
                "--resultado",
                result["operation_id"].as_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert_eq!(
            recovered.status.code(),
            Some(i32::from(case != "installed"))
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&recovered.stdout).unwrap(),
            *result
        );
        let stages = &events[1..events.len() - 1];
        let expected = match case {
            "installed" => &["waiting", "installing", "restarting"][..],
            "cancelled" => &["waiting"][..],
            _ => &["waiting", "installing"][..],
        };
        assert_eq!(stages.len(), expected.len());
        for (event, stage) in stages.iter().zip(expected) {
            assert_eq!(
                *event,
                json!({"schema":1,"type":"progress","stage":stage,"operation_id":result["operation_id"]})
            );
        }
    }
}

fn isolated_install(case: &str) {
    let root = std::env::current_dir().unwrap();
    assert_eq!(root.parent(), Some(Path::new("/tmp")));
    assert_eq!(std::env::var_os("HOME").unwrap(), root);
    assert!(root.join("source-git").is_file());
    update::source::TEST_GIT
        .set(root.join("source-git"))
        .unwrap();
    let run = |args: &str| {
        update::run(
            &args
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(run("--comprobar --json"), std::process::ExitCode::SUCCESS);
    assert!(!root.join("state").exists());
    let scenario = match case {
        "installed" => Case::Success,
        "cancelled" => Case::CancelCli,
        "install_error" => {
            fs::write(root.join("fail"), "").unwrap();
            Case::Failure
        }
        _ => unreachable!(),
    };
    let (client, socket) = UnixStream::pair().unwrap();
    install::TEST_SERVICE
        .set(fs::File::from(OwnedFd::from(client)))
        .unwrap();
    let server = std::thread::spawn(move || {
        daemon(
            Path::new("."),
            fs::File::from(OwnedFd::from(socket)),
            scenario,
        );
    });
    let code = run(&format!(
        "--si --canal development --url {URL} --rama main --sha {SHA} --json"
    ));
    let expected = u8::from(case != "installed");
    assert_eq!(code, std::process::ExitCode::from(expected));
    let result = cli(&["--resultado"], expected.into());
    assert_eq!(result["status"], case);
    // Un fallo previo a la conexión también podría dar install_error.
    let log = fs::read_to_string(root.join("log")).unwrap();
    assert_eq!(
        log,
        match case {
            "installed" => "verify\ninstall\nstop\nstart\nverify\n",
            "cancelled" => "verify\ninstall\n",
            _ => "verify\ninstall\nstop\nstart\nrestore\n",
        }
    );
    server.join().unwrap();
    assert_eq!(
        fs::read_dir(root.join(".cache/omabot/updates"))
            .unwrap()
            .count(),
        0
    );
}
