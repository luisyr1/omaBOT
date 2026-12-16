#[path = "../src/update/build.rs"]
pub mod build;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn script(path: &Path, body: &str) {
    // Si otro test hace fork mientras se escribe el doble, puede heredar el
    // descriptor de escritura e impedir su ejecución (ETXTBSY). Solo el hijo lo abre.
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$1" > "$2""#, "sh"])
        .arg(format!("#!/bin/sh\nset -eu\n{body}\n"))
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "No se pudo escribir {path:?}: {status}");
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn fixture(case: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("tree/apps/desktop")).unwrap();
    fs::write(root.join("case"), case).unwrap();
    script(
        &root.join("timeout"),
        r#"
[ "$1" = --kill-after=1s ]
[ "$2" = 5s ]
shift 2
exec "$@"
"#,
    );
    script(
        &root.join("npm"),
        r#"
[ "$PWD" = "$HOME/tree/apps/desktop" ]
case "$*" in
  'ci --no-audit --no-fund'|'run build') ;;
  *) exit 2 ;;
esac
echo "$1" >> "$HOME/log"
case_name=$(/bin/cat "$HOME/case")
[ "$case_name" != "$1" ]
if [ "$1" = run ]; then
    target=$HOME/tree/.omabot-target
    case "$case_name" in
        redirect) /bin/rmdir "$target"; /bin/ln -s "$HOME/other" "$target" ;;
        replace) /bin/rmdir "$target"; /bin/mkdir -m 700 "$target" ;;
        permissions) /bin/chmod 755 "$target" ;;
        occupied) /bin/mkdir "$target/extra" ;;
    esac
fi
"#,
    );
    script(
        &root.join("cargo"),
        r#"
[ "$PWD" = "$HOME/tree" ]
[ "$RUSTUP_AUTO_INSTALL" = 0 ]
[ "$*" = "build --release --locked --target-dir $CARGO_BUILD_BUILD_DIR -p omabotd -p omabot-cli -p omabot-desktop --features omabot-desktop/custom-protocol" ]
echo cargo >> "$HOME/log"
case_name=$(/bin/cat "$HOME/case")
[ "$case_name" != cargo ]
dir=$CARGO_BUILD_BUILD_DIR/release
if [ "$case_name" = race ]; then
    : > "$HOME/ready"
    tries=0
    while [ ! -f "$HOME/resume" ]; do
        tries=$((tries+1))
        [ "$tries" -lt 500 ] || exit 4
        /bin/sleep 0.01
    done
fi
/bin/mkdir "$dir"
cd "$dir"
for name in omabot omabotd omabot-desktop; do
    [ "$case_name" != "$name" ] || continue
    /bin/cp "$HOME/$name" "$name"
done
if [ "$case_name" = mode ]; then /bin/chmod 600 omabot-desktop; fi
if [ "$case_name" = link ]; then /bin/ln -sf omabot omabot-desktop; fi
"#,
    );
    script(&root.join("omabot-desktop"), "exit 3");
    script(
        &root.join("omabot"),
        r#"
[ "$*" = --version ]
echo omabot >> "$HOME/log"
echo 'omabot 0.4.0 (aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)'
daemon=$HOME/tree/.omabot-target/release/omabotd
case "$(/bin/cat "$HOME/case")" in
    transient_swap)
        /bin/mv "$daemon" "$HOME/saved"
        /bin/cp "$HOME/newer" "$daemon" ;;
    transient_write) /bin/cat "$HOME/newer" > "$daemon" ;;
esac
[ "$(/bin/cat "$HOME/case")" != version_error ]
"#,
    );
    script(
        &root.join("omabotd"),
        r#"
[ "$*" = --version ]
echo omabotd >> "$HOME/log"
dir=$HOME/tree/.omabot-target/release
case "$(/bin/cat "$HOME/case")" in
    daemon_version) echo 'omabotd 0.3.0'; exit 0 ;;
    remove_desktop) /bin/mv "$dir/omabot-desktop" "$HOME/removed" ;;
    swap) /bin/mv "$HOME/older" "$dir/omabot" ;;
    identical) /bin/mv "$HOME/omabot" "$dir/omabot" ;;
    overwrite) /bin/cat "$HOME/older" > "$dir/omabot" ;;
esac
echo 'omabotd 0.4.0'
"#,
    );
    tmp
}

fn prepare(root: &Path, version: &str, sha: &str) -> std::io::Result<PathBuf> {
    let home = root.as_os_str();
    build::prepare_in(&root.join("tree"), version, sha, home, home)
}

#[test]
fn rejects_temporary_daemon_replacement() {
    check_restored_daemon("transient_swap");
}

#[test]
fn rejects_temporary_daemon_overwrite() {
    check_restored_daemon("transient_write");
}

fn check_restored_daemon(case: &str) {
    let tmp = fixture(case);
    let root = tmp.path();
    let restore = r#"
daemon=$HOME/tree/.omabot-target/release/omabotd
if [ -f "$HOME/saved" ]; then
    /bin/mv "$HOME/saved" "$daemon"
else
    /bin/cat "$HOME/omabotd" > "$daemon"
fi
echo restored >> "$HOME/log"
"#;
    for (name, version) in [("omabotd", "0.3.0"), ("newer", "0.4.0")] {
        let body = format!("echo 'omabotd {version}'\n{restore}");
        script(&root.join(name), &body);
    }
    let result = prepare(root, "0.4.0", SHA);
    let log = fs::read_to_string(root.join("log")).unwrap();
    assert!(log.ends_with("restored\n"));
    assert_eq!(
        fs::read(root.join("tree/.omabot-target/release/omabotd")).unwrap(),
        fs::read(root.join("omabotd")).unwrap()
    );
    let err = result.unwrap_err();
    assert_eq!(err.to_string(), "Identidad incorrecta de omabotd");
}

#[test]
fn cargo_writes_to_reserved_directory_after_rename() {
    let tmp = fixture("race");
    let root = tmp.path();
    let other = root.join("other");
    let target = root.join("tree/.omabot-target");
    fs::create_dir(&other).unwrap();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| prepare(root, "0.4.0", SHA));
        let start = std::time::Instant::now();
        while !root.join("ready").exists() {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        fs::rename(&target, root.join("reserved")).unwrap();
        std::os::unix::fs::symlink(&other, &target).unwrap();
        fs::write(root.join("resume"), "").unwrap();
        assert!(worker.join().unwrap().is_err());
    });
    assert!(other.read_dir().unwrap().next().is_none());
    assert!(root.join("reserved/release/omabot").is_file());
}

#[test]
fn rejects_replaced_or_rewritten_cli_after_probe() {
    for case in ["swap", "identical", "overwrite"] {
        let tmp = fixture(case);
        let root = tmp.path();
        script(
            &root.join("older"),
            "echo 'omabot 0.3.0 (bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb)'",
        );
        let err = prepare(root, "0.4.0", SHA).unwrap_err();
        assert_eq!(err.to_string(), "Ha cambiado el ejecutable omabot");
    }
}

#[test]
fn rejects_changed_target_before_cargo() {
    for case in ["redirect", "replace", "permissions", "occupied"] {
        let tmp = fixture(case);
        let root = tmp.path();
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        let Err(err) = prepare(root, "0.4.0", SHA) else {
            panic!("{case}: se aceptó el destino modificado");
        };
        let expected = match case {
            "occupied" => "El destino de compilación ya no está vacío",
            _ => "El destino de compilación ha cambiado",
        };
        assert_eq!(err.to_string(), expected, "{case}: prepare: {err:?}");
        let log = fs::read_to_string(root.join("log")).unwrap_or_else(|e| {
            panic!("{case}: error al leer el registro ({e}), prepare devolvió {err:?}")
        });
        assert_eq!(log, "ci\nrun\n", "{case}");
        assert!(other.read_dir().unwrap().next().is_none(), "{case}");
    }
}

#[test]
fn rejects_desktop_removed_by_last_probe() {
    let tmp = fixture("remove_desktop");
    let err = prepare(tmp.path(), "0.4.0", SHA).unwrap_err();
    assert!(tmp.path().join("removed").is_file());
    assert_eq!(err.to_string(), "Falta el ejecutable omabot-desktop");
}

#[test]
fn builds_once_in_a_fresh_target() {
    let tmp = fixture("ok");
    let root = tmp.path();
    let release = prepare(root, "0.4.0", SHA).unwrap();
    assert_eq!(release, root.join("tree/.omabot-target/release"));
    assert!(release.join("omabot-desktop").is_file());
    assert!(prepare(root, "0.4.0", SHA).is_err());
    assert_eq!(
        fs::read_to_string(root.join("log")).unwrap(),
        "ci\nrun\ncargo\nomabot\nomabotd\n"
    );
}

#[test]
fn stops_at_first_failed_step_or_incomplete_release() {
    for case in [
        "ci",
        "run",
        "cargo",
        "omabot",
        "omabotd",
        "omabot-desktop",
        "mode",
        "link",
    ] {
        let tmp = fixture(case);
        assert!(prepare(tmp.path(), "0.4.0", SHA).is_err(), "{case}");
        let expected = match case {
            "ci" => "ci\n",
            "run" => "ci\nrun\n",
            _ => "ci\nrun\ncargo\n",
        };
        assert_eq!(
            fs::read_to_string(tmp.path().join("log")).unwrap(),
            expected
        );
    }
}

#[test]
fn rejects_wrong_version_revision_or_failed_probe() {
    for (case, version, sha) in [
        ("ok", "0.4.1", SHA),
        ("ok", "0.4.0", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab"),
        ("version_error", "0.4.0", SHA),
    ] {
        let tmp = fixture(case);
        let err = prepare(tmp.path(), version, sha).unwrap_err();
        assert_eq!(err.to_string(), "Identidad incorrecta de omabot");
    }
    let tmp = fixture("daemon_version");
    let err = prepare(tmp.path(), "0.4.0", SHA).unwrap_err();
    assert_eq!(err.to_string(), "Identidad incorrecta de omabotd");
}
