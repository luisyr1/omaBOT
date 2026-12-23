#[path = "../src/update/source.rs"]
pub mod source;

use omabot_config::UpdateSettings;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=fixture", "-c", "user.email="])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn commit(repo: &Path, value: &str) -> String {
    fs::write(repo.join("value"), value).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", value]);
    git(repo, &["rev-parse", "HEAD"])
}

fn fixture(root: &Path) -> UpdateSettings {
    git(root, &["init", "--template=", "-b", "main", "repo"]);
    let repo = root.join("repo");
    fs::write(
        repo.join("Cargo.toml"),
        "[workspace.package]\nversion='0.4.0'\n",
    )
    .unwrap();
    fs::write(repo.join("build.rs"), "compile_error!(\"no compilar\");").unwrap();
    commit(&repo, "one");
    UpdateSettings {
        url: repo.to_str().unwrap().into(),
        ..UpdateSettings::default()
    }
}

#[test]
fn validates_workspace_version_without_building() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let root = tmp.path();
    let origin = fixture(root);
    let repo = root.join("repo");
    let query_version = |version: &str| {
        fs::write(
            repo.join("Cargo.toml"),
            format!("[workspace.package]\nversion='{version}'\n"),
        )
        .unwrap();
        commit(&repo, version);
        source::query_in(&origin, &root.join("cache"))
    };
    let prerelease = "1.2.3-rc.1+build.7";
    assert_eq!(query_version(prerelease).unwrap().version(), prerelease);
    assert_eq!(
        query_version("not-a-version").unwrap_err().to_string(),
        "Versión de origen inválida"
    );
}

#[test]
fn pins_commit_across_branch_changes_and_failed_download() {
    // TMPDIR puede estar dentro de una copia de trabajo.
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let root = tmp.path();
    let origin = fixture(root);
    let repo = root.join("repo");
    let cache = root.join("cache");
    let installed = root.join("installed");
    fs::write(&installed, "original").unwrap();

    let first = source::query_in(&origin, &cache).unwrap();
    let sha = commit(&repo, "two");
    let second = source::query_in(&origin, &cache).unwrap();
    assert_eq!(first.version(), "0.4.0");
    assert_eq!(first.version(), second.version());
    assert_ne!(first.sha(), second.sha());
    assert_eq!(second.sha(), sha);
    assert_eq!(second.origin(), &origin);
    let third = commit(&repo, "three");
    fs::write(repo.join("value"), "sin confirmar").unwrap();

    let tree = second.download().unwrap();
    assert!(tree.starts_with(cache.join("omabot/updates")));
    assert_eq!(git(&tree, &["rev-parse", "HEAD"]), sha);
    assert_eq!(fs::read_to_string(tree.join("value")).unwrap(), "two");

    let offline = root.join("offline");
    fs::rename(&repo, &offline).unwrap();
    assert!(second.download().is_err());
    assert_eq!(
        fs::read_dir(cache.join("omabot/updates")).unwrap().count(),
        1
    );
    assert_eq!(fs::read_to_string(installed).unwrap(), "original");
    assert_eq!(git(&offline, &["rev-parse", "HEAD"]), third);
    assert_eq!(
        fs::read_to_string(offline.join("value")).unwrap(),
        "sin confirmar"
    );
    assert_eq!(git(&tree, &["rev-parse", "HEAD"]), sha);
}

#[test]
fn rejects_unsafe_cache_and_repository_links() {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let root = tmp.path();
    let origin = fixture(root);
    let repo = root.join("repo");
    let cache = root.join("cache");
    let pinned = source::query_in(&origin, &cache).unwrap();
    fs::remove_dir(cache.join("omabot/updates")).unwrap();
    symlink(&repo, cache.join("omabot/updates")).unwrap();
    assert!(pinned.download().is_err());
    for path in [Path::new("relative"), &root.join("../bad"), &repo, &cache] {
        assert!(source::query_in(&origin, path).is_err());
    }
    assert!(git(&repo, &["status", "--porcelain"]).is_empty());
    symlink("../../outside", repo.join("escape")).unwrap();
    commit(&repo, "link");
    assert!(source::query_in(&origin, &root.join("other")).is_err());
}

#[test]
fn isolates_git_and_uses_xdg() {
    // Ejecutar en un proceso aparte para no cambiar el entorno de otras pruebas.
    if let Some(url) = std::env::var_os("OMABOT_TEST_SOURCE_CHILD") {
        let root = std::env::current_dir().unwrap();
        let origin = UpdateSettings {
            url: url.into_string().unwrap(),
            ..UpdateSettings::default()
        };
        let revision = source::query(&origin).unwrap();
        let tree = revision.download().unwrap();
        assert!(tree.starts_with(root.join("xdg/omabot/updates")));
        assert!(!root.join("foreign").exists());
        return;
    }
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let origin = fixture(tmp.path());
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "isolates_git_and_uses_xdg"])
        .current_dir(tmp.path())
        .env_clear()
        .env("OMABOT_TEST_SOURCE_CHILD", origin.url)
        .env("XDG_CACHE_HOME", tmp.path().join("xdg"))
        .env("GIT_DIR", tmp.path().join("foreign"))
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn keyring_helper_can_only_read() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let helper = tmp.path().join("helper");
    let log = tmp.path().join("log");
    fs::write(
        &helper,
        format!(
            "#!/bin/sh\necho \"$1\" >> '{}'\ncat > /dev/null\necho username=ficticio\necho password=ficticia\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |action: &str, extra: &str| {
        let mut child = Command::new("git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(source::credential_args(&helper))
            .args(["credential", action])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        write!(
            child.stdin.take().unwrap(),
            "protocol=https\nhost=forja.example\n{extra}\n"
        )
        .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(run("fill", "").contains("password=ficticia"));
    let known = "username=ficticio\npassword=ficticia\n";
    run("approve", known);
    run("reject", known);
    assert_eq!(fs::read_to_string(&log).unwrap(), "get\n");
}

#[test]
fn only_an_enabled_keyring_reaches_the_download() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let root = tmp.path();
    let mut origin = fixture(root);
    let wrapper = root.join("git");
    let log = root.join("args");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec /usr/bin/git \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let query = |origin: &UpdateSettings| {
        let _ = fs::remove_file(&log);
        let timeout = std::time::Duration::from_secs(30);
        let result = source::query_with(origin, &root.join("cache"), &wrapper, timeout);
        (result.is_ok(), fs::read_to_string(&log).unwrap())
    };

    let (ok, args) = query(&origin);
    assert!(ok && !args.contains("credential") && !args.contains("followRedirects"));

    origin.keyring = true;
    let (ok, args) = query(&origin);
    let with_helper: Vec<_> = args
        .lines()
        .filter(|line| line.contains("credential.helper="))
        .collect();
    // Sin el ayudante de la distribución no se descarga nada, ni a escondidas sin acceso.
    if ok {
        assert_eq!(with_helper.len(), 1, "{args}");
        assert!(with_helper[0].contains("http.followRedirects=false"));
        assert!(with_helper[0].contains(" fetch "));
    } else {
        assert!(!args.contains(" fetch "), "{args}");
    }
}
