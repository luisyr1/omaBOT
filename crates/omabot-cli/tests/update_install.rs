#[path = "../src/update/build.rs"]
pub mod build;
#[path = "../src/update/install.rs"]
pub mod install;
#[path = "update_support.rs"]
mod update_support;

use install::Stage::{Installing, Restarting, Waiting};
use omabot_proto::update::{UPDATE_CAPABILITY, UpdateAction, UpdateRequest};
use omabot_proto::{ClientMessage, Request, to_line};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const DATA: &str = "bots=a,b\nconversaciones=1,2,3\nencargo=pendiente\n";

fn executable(path: &Path, body: &str) {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(format!("#!/bin/sh\nset -eu\n{body}\n").as_bytes())
        .unwrap();
    drop(stdin);
    assert!(
        child.wait().unwrap().success(),
        "no se pudo escribir el guion"
    );
}

fn fixture(case: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let release = root.join("inputs");
    fs::create_dir_all(&release).unwrap();
    for dir in [".local/bin", "data", "run", "tools", "tree/apps/desktop"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(root.join("case"), case).unwrap();
    fs::write(root.join("data/state"), DATA).unwrap();
    fs::write(root.join("config"), "tema=oscuro").unwrap();
    fs::write(root.join("log"), "").unwrap();
    fs::write(root.join("active"), ID).unwrap();
    for name in ["omabot", "omabotd", "omabot-desktop"] {
        executable(
            &root.join(".local/bin").join(name),
            &format!("echo '{name} 0.3.0'"),
        );
    }
    executable(
        &release.join("omabot"),
        &format!("echo 'omabot 0.4.0 ({SHA})'"),
    );
    executable(&release.join("omabotd"), "echo 'omabotd 0.4.0'");
    executable(&release.join("omabot-desktop"), "exit 42");
    executable(&root.join("tools/npm"), "exit 0");
    executable(&root.join("tools/timeout"), "exec /usr/bin/timeout \"$@\"");
    executable(
        &root.join("tools/cargo"),
        r#"
echo cargo >> "$HOME/build-log"
/bin/cp -r "$HOME/inputs" "$CARGO_BUILD_BUILD_DIR/release"
"#,
    );
    executable(
        &root.join("tools/git"),
        r#"
[ "$1 $2 $3" = "--no-replace-objects cat-file blob" ]
case "$4" in
  aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:scripts/install.sh) /bin/cat selected ;;
  aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:*) echo recurso ;;
  *) exit 2 ;;
esac
"#,
    );
    executable(
        &root.join("tools/systemctl"),
        r#"
[ "$1" = --user ]
[ "$3" = omabotd.service ]
echo "$2" >> "$HOME/log"
case "$2" in
  stop)
    if [ -f "$HOME/closed" ]; then
        [ "$(/bin/cat "$HOME/active")" = failed ]
        [ "$("$HOME/.local/bin/omabotd" --version)" = "omabotd 0.4.0" ]
        /bin/rm "$HOME/active"
        exit 0
    fi
    /bin/rm "$HOME/active"
    if [ "$(/bin/cat "$HOME/case")" = disconnect ] ||
       [ "$(/bin/cat "$HOME/case")" = failure ]; then
        /bin/rm "$HOME/guard"
        /usr/bin/timeout 5 /bin/sh -c 'while [ ! -f "$HOME/closed" ]; do /bin/sleep 0.01; done'
    fi ;;
  start)
    if [ "$(/bin/cat "$HOME/case")" = failure ] &&
       [ "$("$HOME/.local/bin/omabot" --version)" != "omabot 0.3.0" ]; then
        echo failed > "$HOME/active"
        exit 1
    fi
    echo bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb > "$HOME/active" ;;
  is-active) [ -f "$HOME/active" ] ;;
  *) exit 2 ;;
esac
"#,
    );
    // El checkout puede haber cambiado desde la compilación.
    fs::create_dir(root.join("tree/scripts")).unwrap();
    executable(&root.join("tree/scripts/install.sh"), "exit 99");
    // Ejecutar el analizador y la parada del instalador con systemd simulado.
    let script = include_str!("../../../scripts/install.sh");
    let (_, tail) = script.split_once("package_version() {").unwrap();
    let (body, _) = tail.split_once("\n}").unwrap();
    let (_, tail) = script.split_once("authorize_update_stop() {").unwrap();
    let (authorize, _) = tail.split_once("\n}").unwrap();
    let (_, tail) = script.split_once("  stop_service() {").unwrap();
    let (stop, _) = tail.split_once("\n  }").unwrap();
    let (_, tail) = script.split_once("  rollback_install() {").unwrap();
    let (rollback, _) = tail.split_once("\n  trap finish_install EXIT").unwrap();
    let (_, tail) = script.split_once("  forget_old_unit() {").unwrap();
    let (forget, _) = tail.split_once("\n  }").unwrap();
    let (_, tail) = script.split_once("cli_package=0\n").unwrap();
    let (options, _) = tail.split_once("\nfi\n").unwrap();
    executable(
        &root.join("tree/selected"),
        &r#"
cli_package=0
CLI_OPTIONS
fi
[[ "$cli_package" == 1 ]]
authorize_update_stop() {AUTHORIZE_BODY
}
[ "$PWD" = "$HOME/tree/.omabot-package" ]
[ -f "$HOME/guard" ] || [ -f "$HOME/closed" ]
[ -f packaging/systemd/restore-install-backup.py ]
[ -f scripts/entorno-linux.sh ]
if [ "$1" = --verificar-servicio ]; then
    [ "$#" = 4 ]
    [ "$2" = "$HOME/data" ]
    [ "$3" = "$XDG_RUNTIME_DIR/omabot.sock" ]
    systemctl --user is-active omabotd.service
    [ "$4" = "$(/bin/cat "$HOME/active")" ]
    exit
fi
[ "$#" = 1 ]
[ "$1" = --yes ]
[ -f "$HOME/ready" ]
PATH=/usr/bin:/bin /bin/bash -euo pipefail <<'CHECK'
package_version() {PARSER_BODY
}
identity=$(package_version ./omabot omabot)
[[ "$identity" == "0.4.0 (aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)" ]]
[[ $(package_version ./omabotd omabotd) == "${identity%% *}" ]]
[[ $(package_version "$HOME/.local/bin/omabot" omabot) == 0.3.0 ]]
CHECK
echo install >> "$HOME/log"
if [[ $(/bin/cat "$HOME/case") == no-stop ]]; then exit 0; fi
bin=$HOME/.local/bin
bin_dir=$bin
manager_env= unit= unit_after= block_identity=
systemd() {
    [[ "$2" == show-environment ]] || systemctl --user "${@:2}"
}
publication_identity() { :; }
read_service() { :; }
check_loaded_unit() { :; }
check_service_stopped() { [ ! -f "$HOME/active" ]; }
stop_service() {STOP_BODY
}
case "$(/bin/cat "$HOME/case")" in
    renew-busy|expired)
        /usr/bin/timeout 20 /bin/sh -c 'while [ ! -f "$HOME/lost" ]; do /bin/sleep 0.02; done' ;;
esac
stop_service
/bin/cp -r "$bin" "$HOME/previous"
/bin/cp "$HOME/data/state" "$HOME/backup"
if [[ $(/bin/cat "$HOME/case") == failure ]]; then
    # La trampa y la reversión son las del instalador. Solo se simulan
    # los cerrojos, el registro y las operaciones del servicio.
    forget_old_unit() {FORGET_BODY
    }
    rollback_install() {ROLLBACK_BODY
    phase="arrancar omaBOT" operation_dir=$HOME/previous old_version=0.3.0
    build=0 migration_backup=
    guard_uncertain=0 installed_service=1 service=1 unit_written=0 was_active=1
    start_attempted=1 start_authorized=1 original_schema=1 installation_id=fixture
    names=(omabot omabotd omabot-desktop)
    declare -A attempted previous published
    publication_identity() { /bin/stat -c '%d:%i' "$1"; }
    unit=packaging/systemd/omabotd.service
    # Una carpeta no se deja borrar: la copia que sobra no puede impedir la vuelta atrás.
    old_unit=$HOME/sobra new_unit=
    /bin/mkdir "$old_unit"
    unit_after=$(publication_identity "$unit")
    ln() { /bin/ln "$@"; }
    mv() { /bin/mv "$@"; }
    for name in "${names[@]}"; do
        previous[$name]=$(publication_identity "$bin/$name")
        ln "$bin/$name" "$operation_dir/old-link-$name"
        /bin/cp "$bin/$name" "$operation_dir/old-$name"
        /bin/cp --remove-destination "$name" "$bin/$name"
        published[$name]=$(publication_identity "$bin/$name")
        attempted[$name]=1
    done
    block_start() { [[ -f "$HOME/closed" && ! -e /proc/self/fd/$update_fd ]]; }
    start_profile_guard() { check_service_stopped && guard_pid=1; }
    stop_profile_guard() { :; }
    profile_guard_held() { [[ $guard_pid == 1 ]]; }
    release_profile_guard() { echo restore >> "$HOME/log"; }
    restart_previous() { systemctl --user start omabotd.service; }
    hash_file() { :; }
    write_path_entry() { :; }
    cleanup_old_records() { :; }
    unblock_start() { :; }
    explain_rejected_dropin() { :; }
    cleanup_build() { :; }
    cleanup_operation() { :; }
    trap finish_install EXIT
else
    /bin/cp omabot omabotd omabot-desktop "$bin/"
fi
systemctl --user start omabotd.service
case "$(/bin/cat "$HOME/case")" in
  profile) echo otro > "$HOME/active" ;;
  stopped) /bin/rm "$HOME/active" ;;
  sha) /bin/sed -i 's/aaaa/cccc/g' "$bin/omabot" ;;
  desktop) echo cambiado >> "$bin/omabot-desktop" ;;
  permissions) /bin/chmod 600 "$bin/omabot-desktop" ;;
esac
"#
        .replace("PARSER_BODY", body)
        .replace("CLI_OPTIONS", options)
        .replace("STOP_BODY", stop)
        .replace("ROLLBACK_BODY", rollback)
        .replace("FORGET_BODY", forget)
        .replace("AUTHORIZE_BODY", authorize),
    );
    tmp
}

fn run(root: &Path) -> io::Result<()> {
    let path = root.join("tools");
    let tree = root.join("tree");
    let candidate =
        build::prepare_candidate_in(&tree, "0.4.0", SHA, path.as_os_str(), root.as_os_str())?;
    let release = candidate.release();
    let case = fs::read_to_string(root.join("case"))?;
    match case.as_str() {
        "changed" => executable(&release.join("omabot-desktop"), "exit 43"),
        "replace" | "rewrite" => {
            fs::copy(root.join("old"), release.join("omabotd"))?;
        }
        _ => {}
    }
    let profile = install::Profile {
        home: root,
        path: path.as_os_str(),
        runtime: &root.join("run"),
        data: &root.join("data"),
        socket: &root.join("run/omabot.sock"),
        id: if case == "stale" {
            "cccccccccccccccccccccccccccccccc"
        } else {
            ID
        },
    };
    // Descriptores anónimos con lectura y escritura ordinarias, sin red.
    let (client, server) = UnixStream::pair()?;
    std::thread::scope(|scope| {
        scope.spawn(|| daemon(root, &case, fs::File::from(OwnedFd::from(server))));
        let current = std::cell::Cell::new(None);
        let mut stages = Vec::new();
        let checkpoint = || {
            assert_eq!(current.get(), Some(Waiting));
            match case.as_str() {
                "cancel" => Err(io::Error::other("Espera cancelada")),
                "swap" => fs::write(root.join("tree/.omabot-package/install.sh"), "exit 0"),
                _ => Ok(()),
            }
        };
        let progress = |stage| {
            current.set(Some(stage));
            stages.push(stage);
            let log = fs::read_to_string(root.join("log")).unwrap();
            match stage {
                Waiting => {
                    assert_eq!(log, "wait\n");
                    fs::write(root.join("waiting"), "").unwrap();
                }
                Installing => {
                    assert!(!root.join("waiting").exists());
                    assert!(!log.contains("stop\n"));
                    fs::write(root.join("installing"), "").unwrap();
                }
                Restarting => assert_eq!(log, "wait\nis-active\ninstall\nstop\nstart\n"),
            }
        };
        let connect = |path: &Path| {
            assert_eq!(path, root.join("run/omabot.sock"));
            Ok(fs::File::from(OwnedFd::from(client)))
        };
        let spawn = |command: &mut Command| {
            if case == "spawn-error" {
                return Err(io::Error::other("Fallo de lanzamiento"));
            }
            update_support::retry_executable_file_busy(|| command.spawn())
        };
        let handoff = || {
            assert_eq!(current.get(), Some(Waiting));
            fs::remove_file(root.join("waiting")).map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => io::Error::other("Cancelación aceptada"),
                _ => error,
            })
        };
        let result = install::reinstall_observed(
            candidate, &profile, checkpoint, handoff, progress, connect, spawn,
        );
        let expected: &[install::Stage] = match case.as_str() {
            "legacy" | "legacy-candidate" | "changed" | "replace" | "rewrite" => &[],
            "cancel" | "swap" | "foreign" | "busy" | "last-swap" | "stale" | "spawn-error"
            | "late-cancel" => &[Waiting],
            "ok" | "disconnect" | "profile" | "stopped" => &[Waiting, Installing, Restarting],
            "no-stop" | "renew-busy" | "expired" | "last-busy" | "failure" | "sha" | "desktop"
            | "permissions" => &[Waiting, Installing],
            _ => panic!("Caso sin etapas esperadas: {case}"),
        };
        assert_eq!(stages, expected, "{case}");
        result
    })
}

fn daemon(root: &Path, case: &str, mut socket: fs::File) {
    let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
    let Some(line) = lines.next() else { return };
    let hello: ClientMessage = serde_json::from_str(&line.unwrap()).unwrap();
    assert!(matches!(hello.req, Request::Hello { .. }));
    fs::write(root.join("log"), "wait\n").unwrap();
    let capabilities = if case == "legacy" {
        vec![]
    } else {
        vec![UPDATE_CAPABILITY]
    };
    let reply = json!({"type":"hello","protocol_version":omabot_proto::PROTOCOL_VERSION,
        "daemon_version":"0.3.0","capabilities":capabilities});
    let mut send = |id, reply: Value| {
        let line = to_line(&json!({"kind":"reply","id":id,"reply":reply}));
        socket.write_all(line.as_bytes()).unwrap();
    };
    send(hello.id, reply);
    let mut operation = None;
    let mut prepares = 0;
    for line in lines.by_ref() {
        assert_ne!(case, "legacy");
        let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let req: UpdateRequest = serde_json::from_value(msg["req"].clone()).unwrap();
        assert_eq!(*operation.get_or_insert(req.operation_id), req.operation_id);
        let mut id = req.operation_id;
        let state = match req.action {
            UpdateAction::PrepareUpdate => {
                prepares += 1;
                if prepares == 1 {
                    fs::write(root.join("guard"), "").unwrap();
                }
                if case == "foreign" {
                    id = omabot_proto::MessageId::nil();
                }
                if prepares == 2 && case == "late-cancel" {
                    fs::remove_file(root.join("waiting")).unwrap();
                }
                if prepares == 2 && case == "last-swap" {
                    executable(
                        &root.join("tree/.omabot-package/install.sh"),
                        "echo cambiado > \"$HOME/executed\"",
                    );
                }
                if prepares == 3 && case == "expired" {
                    fs::remove_file(root.join("guard")).unwrap();
                    drop(lines);
                    drop(socket);
                    fs::write(root.join("lost"), "").unwrap();
                    return;
                }
                if prepares == 3 && case == "renew-busy" {
                    fs::write(root.join("lost"), "").unwrap();
                }
                if (prepares == 1 && matches!(case, "ok" | "cancel"))
                    || (prepares == 2 && case == "busy")
                    || (prepares == 3 && case == "renew-busy")
                {
                    assert!(!root.join("previous").exists());
                    "waiting"
                } else {
                    fs::write(root.join("ready"), "").unwrap();
                    "ready"
                }
            }
            UpdateAction::CancelUpdate => {
                fs::remove_file(root.join("guard")).unwrap();
                "cancelled"
            }
            UpdateAction::QueryUpdate => {
                assert!(root.join("installing").exists());
                assert_ne!(case, "late-cancel");
                assert!(prepares >= 2);
                assert!(!root.join("previous").exists());
                if case == "last-busy" {
                    "waiting"
                } else {
                    "ready"
                }
            }
        };
        send(
            msg["id"].as_u64().unwrap(),
            json!({"type":"update_status","operation_id":id,"state":state}),
        );
        if matches!(case, "disconnect" | "failure") && req.action == UpdateAction::QueryUpdate {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while root.join("guard").exists() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            drop(lines);
            drop(socket);
            fs::write(root.join("closed"), "").unwrap();
            return;
        }
    }
    if case == "ok" {
        assert!(prepares >= 3);
    }
}

fn check(root: &Path, log: &str) {
    assert!(!root.join("guard").exists());
    assert_eq!(
        fs::read_to_string(root.join("build-log")).unwrap(),
        "cargo\n"
    );
    assert_eq!(fs::read_to_string(root.join("log")).unwrap(), log);
    assert_eq!(fs::read_to_string(root.join("data/state")).unwrap(), DATA);
    assert_eq!(
        fs::read_to_string(root.join("config")).unwrap(),
        "tema=oscuro"
    );
}

#[test]
fn stale_profile_cannot_stop_the_service() {
    let tmp = fixture("stale");
    assert!(run(tmp.path()).is_err());
    check(tmp.path(), "wait\nis-active\n");
}

#[test]
fn rejects_changed_desktop_between_phases() {
    let tmp = fixture("changed");
    assert_eq!(
        run(tmp.path()).unwrap_err().to_string(),
        "Ha cambiado el ejecutable omabot-desktop"
    );
    check(tmp.path(), "");
}

#[test]
fn rejects_temporary_daemon_replacement() {
    transient_daemon("replace");
}

#[test]
fn rejects_temporary_daemon_rewrite() {
    transient_daemon("rewrite");
}

fn transient_daemon(case: &str) {
    let tmp = fixture(case);
    let root = tmp.path();
    executable(&root.join("old"), "echo 'omabotd 0.3.0'");
    executable(
        &root.join("inputs/omabot"),
        r#"
echo 'omabot 0.4.0 (aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)'
[ "$PWD" = "$HOME/tree/.omabot-package" ] || exit 0
daemon=$HOME/tree/.omabot-package/omabotd
[ ! -f "$HOME/previous/omabot" ] || daemon=$HOME/.local/bin/omabotd
if [ "$(/bin/cat "$HOME/case")" = replace ]; then
    /bin/mv "$daemon" "$HOME/saved"
    /bin/cp "$HOME/inputs/omabotd" "$daemon"
else
    /bin/cat "$HOME/inputs/omabotd" > "$daemon"
fi
"#,
    );
    executable(
        &root.join("inputs/omabotd"),
        r#"
echo 'omabotd 0.4.0'
[ "$PWD" = "$HOME/tree/.omabot-package" ] || exit 0
if [ -f "$HOME/saved" ]; then
    /bin/mv "$HOME/saved" "$0"
else
    /bin/cat "$HOME/old" > "$0"
fi
"#,
    );
    assert_eq!(
        run(root).unwrap_err().to_string(),
        "Ha cambiado el ejecutable omabotd"
    );
    check(root, "");
}

#[test]
fn one_install_one_restart_and_read_only_verification() {
    let tmp = fixture("ok");
    run(tmp.path()).unwrap();
    assert_eq!(fs::read_to_string(tmp.path().join("backup")).unwrap(), DATA);
    check(
        tmp.path(),
        "wait\nis-active\ninstall\nstop\nstart\nis-active\n",
    );
}

#[test]
fn failed_launch_stays_in_waiting() {
    let tmp = fixture("spawn-error");
    let root = tmp.path();
    assert_eq!(run(root).unwrap_err().to_string(), "Fallo de lanzamiento");
    assert!(root.join("waiting").exists());
    check(root, "wait\nis-active\n");
}

#[test]
fn cancellation_during_final_prepare_denies_stop_and_waits_for_child() {
    let tmp = fixture("late-cancel");
    let root = tmp.path();
    assert_eq!(run(root).unwrap_err().to_string(), "Cancelación aceptada");
    assert_eq!(fs::read_to_string(root.join("active")).unwrap(), ID);
    assert!(!root.join("previous").exists());
    check(root, "wait\nis-active\ninstall\n");
}

#[test]
fn installer_exiting_without_requesting_stop_does_not_report_restart() {
    let tmp = fixture("no-stop");
    assert!(run(tmp.path()).is_err());
    check(tmp.path(), "wait\nis-active\ninstall\n");
}

#[test]
fn waiting_on_renewal_prevents_stop() {
    denied_stop("renew-busy");
}

#[test]
fn lost_connection_before_stop_never_allows_expired_wait() {
    denied_stop("expired");
}

#[test]
fn waiting_at_stop_prevents_stop() {
    denied_stop("last-busy");
}

fn denied_stop(case: &str) {
    let tmp = fixture(case);
    let root = tmp.path();
    assert!(run(root).is_err());
    if case != "last-busy" {
        assert!(root.join("lost").exists());
    }
    assert!(!root.join("previous").exists());
    assert_eq!(fs::read_to_string(root.join("active")).unwrap(), ID);
    check(root, "wait\nis-active\ninstall\n");
}

#[test]
fn installer_replaced_during_final_ready_is_never_executed() {
    let tmp = fixture("last-swap");
    let error = run(tmp.path()).unwrap_err();
    assert!(!tmp.path().join("executed").exists());
    assert_eq!(error.to_string(), "Ha cambiado install.sh");
    check(tmp.path(), "wait\nis-active\n");
}

#[test]
fn restarting_closes_the_original_connection() {
    let tmp = fixture("disconnect");
    run(tmp.path()).unwrap();
    assert!(tmp.path().join("closed").exists());
    check(
        tmp.path(),
        "wait\nis-active\ninstall\nstop\nstart\nis-active\n",
    );
}

#[test]
fn rollback_does_not_turn_start_failure_into_success() {
    let tmp = fixture("failure");
    let root = tmp.path();
    let names = ["omabot", "omabotd", "omabot-desktop"];
    let bin = root.join(".local/bin");
    let inodes = || names.map(|name| fs::metadata(bin.join(name)).unwrap().ino());
    let original = inodes();
    assert_eq!(
        run(root).unwrap_err().to_string(),
        "Falló la reinstalación de omaBOT"
    );
    assert_eq!(inodes(), original);
    assert_eq!(fs::read_to_string(root.join("active")).unwrap().trim(), ID);
    assert!(root.join("closed").exists());
    check(
        root,
        "wait\nis-active\ninstall\nstop\nstart\nstop\nrestore\nstart\n",
    );
    assert_eq!(fs::read_to_string(root.join("backup")).unwrap(), DATA);
    for name in names {
        assert_eq!(
            fs::read(bin.join(name)).unwrap(),
            fs::read(root.join("previous").join(name)).unwrap()
        );
    }
}

#[test]
fn rejects_false_success() {
    for case in ["profile", "stopped"] {
        let tmp = fixture(case);
        assert!(run(tmp.path()).is_err(), "{case}");
        check(
            tmp.path(),
            "wait\nis-active\ninstall\nstop\nstart\nis-active\n",
        );
    }
    for case in ["sha", "desktop", "permissions"] {
        let tmp = fixture(case);
        assert!(run(tmp.path()).is_err(), "{case}");
        check(tmp.path(), "wait\nis-active\ninstall\nstop\nstart\n");
    }
}

#[test]
fn unsafe_wait_or_replaced_installer_never_stops_service() {
    for case in ["legacy", "cancel", "swap", "foreign", "busy"] {
        let tmp = fixture(case);
        let error = run(tmp.path()).unwrap_err();
        if case == "legacy" {
            assert!(error.to_string().contains("actualiza manualmente"));
        }
        let log = if case == "busy" {
            "wait\nis-active\n"
        } else {
            "wait\n"
        };
        check(tmp.path(), log);
    }
}

#[test]
fn rejects_legacy_candidate_before_waiting() {
    let tmp = fixture("legacy-candidate");
    executable(&tmp.path().join("inputs/omabot"), "echo 'omabot 0.4.0'");
    assert!(run(tmp.path()).is_err());
    check(tmp.path(), "");
}

#[test]
fn package_parser_accepts_cli_with_sha_and_daemon_version() {
    let script = include_str!("../../../scripts/install.sh");
    let (_, tail) = script.split_once("package_version() {").unwrap();
    let (body, _) = tail.split_once("\n}").unwrap();
    let tmp = fixture("ok");
    let identity = |name| {
        let output = Command::new("/bin/bash")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .current_dir(tmp.path().join("inputs"))
            .arg("-c")
            .arg(format!(
                "package_version() {{{body}\n}}\npackage_version \"./$1\" \"$1\""
            ))
            .args(["test", name])
            .output()
            .unwrap();
        assert!(output.status.success(), "package_version rechazó {name}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(identity("omabotd"), "0.4.0");
    assert_eq!(identity("omabot"), format!("0.4.0 ({SHA})"));
}
