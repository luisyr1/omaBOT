//! Identidad de la CLI compilada. Nunca se consulta Git al ejecutar el binario.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildIdentity<'a> {
    pub version: &'a str,
    pub sha: Option<&'a str>,
}

impl BuildIdentity<'static> {
    pub fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION"),
            sha: option_env!("OMABOT_BUILD_SHA").filter(|sha| !sha.is_empty()),
        }
    }
}

impl fmt::Display for BuildIdentity<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let revision = self.sha.unwrap_or("revisión desconocida");
        write!(f, "{} ({revision})", self.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    #[test]
    fn same_version_different_revisions() {
        let first = BuildIdentity {
            version: "0.4.0",
            sha: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        };
        let second = BuildIdentity {
            sha: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab"),
            ..first
        };
        assert_ne!(first, second);
        assert_ne!(first.to_string(), second.to_string());
    }

    #[test]
    fn legacy_installation() {
        let legacy = BuildIdentity {
            version: "0.4.0",
            sha: None,
        };
        assert_eq!(legacy.to_string(), "0.4.0 (revisión desconocida)");
    }

    fn run(dir: &Path, program: &str, args: &[&str], path: &std::ffi::OsStr) -> String {
        let output = Command::new(program)
            .current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("PATH", path)
            .env_remove("CARGO_TARGET_DIR")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    // Ejecutable sin el comando actualizar, desde crates/omabot-cli:
    // CARGO_PKG_VERSION=0.4.0 rustc --edition=2024 --test src/update/identity.rs -o /tmp/identity-test
    #[test]
    fn incremental_build_tracks_head_and_missing_metadata() {
        let root = std::env::temp_dir().join(format!("omabot-identity-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let tree = root.join("a");
        let cli = tree.join("crates/omabot-cli");
        fs::create_dir_all(cli.join("src")).unwrap();
        fs::write(
            cli.join("Cargo.toml"),
            "[package]\nname='fixture'\nversion='0.4.0'\nedition='2024'\n[workspace]\n",
        )
        .unwrap();
        fs::write(cli.join("build.rs"), include_str!("../../build.rs")).unwrap();
        fs::write(cli.join("src/identity.rs"), include_str!("identity.rs")).unwrap();
        fs::write(
            cli.join("src/main.rs"),
            r#"mod identity; fn main() { println!("{}", identity::BuildIdentity::current()); }"#,
        )
        .unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let target = root.join("target");
        let build = |dir: &Path, search: &std::ffi::OsStr| {
            run(
                dir,
                "cargo",
                &[
                    "run",
                    "--offline",
                    "--quiet",
                    "--target-dir",
                    target.to_str().unwrap(),
                ],
                search,
            )
        };
        let git = |args: &[&str]| run(&tree, "git", args, &path);
        git(&["init", "-q"]);
        git(&["add", "crates"]);
        let commit = || {
            git(&[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            ]);
            git(&["rev-parse", "HEAD"])
        };
        let first = commit();
        assert_eq!(build(&cli, &path), format!("0.4.0 ({first})"));
        let second = commit();
        assert_ne!(first, second);
        assert_eq!(build(&cli, &path), format!("0.4.0 ({second})"));

        git(&["worktree", "add", "--detach", "../b", &first]);
        let other = root.join("b/crates/omabot-cli");
        assert_eq!(build(&other, &path), format!("0.4.0 ({first})"));
        assert_eq!(build(&cli, &path), format!("0.4.0 ({second})"));
        assert_eq!(build(&other, &path), format!("0.4.0 ({first})"));

        // Ocultar Git sin quitar del PATH el compilador ni el enlazador.
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink("/bin/false", bin.join("git")).unwrap();
        let missing =
            std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();
        assert_eq!(build(&other, &missing), "0.4.0 (revisión desconocida)");
        assert_eq!(build(&other, &path), format!("0.4.0 ({first})"));

        git(&["checkout", "--detach", &first]);
        assert_eq!(build(&cli, &path), format!("0.4.0 ({first})"));
        fs::rename(tree.join(".git"), root.join("metadata")).unwrap();
        assert_eq!(
            run(&root, "./target/debug/fixture", &[], &path),
            format!("0.4.0 ({first})")
        );
        assert_eq!(build(&cli, &path), "0.4.0 (revisión desconocida)");
        fs::remove_dir_all(root).unwrap();
    }
}
