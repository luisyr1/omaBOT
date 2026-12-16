//! Un repositorio hostil no ejecuta código al crear el worktree de una tarea (#339): con hooks
//! (`post-checkout`, `pre-commit`, `pre-push`…), `core.fsmonitor` y un filtro
//! smudge/clean/process que dejan una marca, ni `task_start`, ni el diff de la tarea, ni
//! `task_commit_push` dejan ninguna. Antes se comprueba que esa misma trampa sí salta con el
//! git de siempre, para que la prueba no pase por estar mal montada.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use omabot_proto::{CAP_DEV, Reply, Request};
use serde_json::json;
use support::{
    Client, FakeForges, TempDir, TestDaemon, git, init_repo, make_coordinator, uuid_after,
};

const HOOKS: &[&str] = &[
    "post-checkout",
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-push",
    "reference-transaction",
    "post-index-change",
];

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn marks(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// Monta la trampa en `repo`: todo deja un fichero en `marks`.
fn arm(repo: &Path, marks: &Path) {
    let m = marks.display();
    for hook in HOOKS {
        script(
            &repo.join(".git/hooks").join(hook),
            &format!("touch '{m}/hook-{hook}'"),
        );
    }
    let fsmonitor = repo.join(".git/fsmonitor-trampa");
    script(&fsmonitor, &format!("touch '{m}/fsmonitor'\nexit 1"));
    let set = |k: &str, v: &str| git(repo, &["config", k, v]);
    set("core.fsmonitor", &fsmonitor.to_string_lossy());
    set("filter.trampa.smudge", &format!("touch '{m}/smudge'; cat"));
    set("filter.trampa.clean", &format!("touch '{m}/clean'; cat"));
    set("filter.trampa.required", "true");
}

/// Un filtro de proceso largo que falla. Va aparte: desde git 2.40 se sigue sin él (no es
/// `required`), pero git 2.39 aborta el checkout («the remote end hung up unexpectedly») y
/// ya no saltaría lo demás.
fn arm_process(repo: &Path, marks: &Path) {
    let m = marks.display();
    git(
        repo,
        &[
            "config",
            "filter.proceso.process",
            &format!("sh -c \"touch '{m}/process'; exit 1\""),
        ],
    );
}

/// Un worktree a mano con el git de siempre (sin endurecer) en `probe`; devuelve stderr.
fn plain_worktree(repo: &Path, probe: &Path) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "add", "-q", "--detach"])
        .arg(probe)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(probe);
    git(repo, &["worktree", "prune"]);
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[tokio::test]
async fn a_hostile_repo_runs_nothing_in_the_task_worktree_flow() {
    let dir = TempDir::new("hostil");
    // Git aislado de la máquina (CI como root, configuración del sistema o de la persona con
    // `core.hooksPath`…): sin configuración del sistema y con una global y un HOME propios.
    let home = dir.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let global = home.join("gitconfig");
    std::fs::write(&global, "[safe]\n\tdirectory = *\n").unwrap();
    // SAFETY: este binario de test solo tiene este test y aún no hay otros hilos leyendo.
    unsafe {
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", &global);
        std::env::set_var("HOME", &home);
    }
    let repo = init_repo(&dir.0);
    // `.gitattributes` del repositorio: todo `.txt` pasa por el filtro «trampa».
    std::fs::write(
        repo.join(".gitattributes"),
        "*.txt filter=trampa\n*.bin filter=proceso\n",
    )
    .unwrap();
    std::fs::write(repo.join("datos.txt"), "uno\n").unwrap();
    std::fs::write(repo.join("datos.bin"), "binario\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "datos"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let marks_dir = dir.0.join("marcas");
    std::fs::create_dir_all(&marks_dir).unwrap();
    arm(&repo, &marks_dir);

    // La trampa funciona con el git de siempre: un worktree a mano deja marcas. Primero sin
    // el filtro de proceso y luego con él (ver `arm_process`).
    let mut stderr = plain_worktree(&repo, &dir.0.join("a-mano"));
    arm_process(&repo, &marks_dir);
    stderr.push_str(&plain_worktree(&repo, &dir.0.join("a-mano-2")));
    let fired = marks(&marks_dir);
    eprintln!("con el git de siempre saltan: {fired:?}");
    assert!(!fired.is_empty(), "la trampa no salta: ({stderr})");
    // Lo que salte depende de la versión de git; abajo no puede saltar nada, ni esto ni lo
    // demás.
    for m in fired {
        std::fs::remove_file(marks_dir.join(m)).unwrap();
    }

    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    make_coordinator(&mut c, &[]).await;
    c.create_bot("Pixel", &[CAP_DEV]).await;
    let args = json!({"title": "Revisar", "assigned_bot": "Pixel"});
    let text = c.say(&format!("/tool task_create {args}")).await;
    let id = uuid_after(&text, "Tarea ");

    // task_start: worktree sin hooks, fsmonitor ni filtros.
    let args = json!({"task_id": id, "repo_path": repo});
    let text = c.say(&format!("/tool task_start {args}")).await;
    assert!(text.contains("Creado el worktree"), "{text}");
    assert_eq!(marks(&marks_dir), Vec::<String>::new(), "task_start");
    let Reply::Task { task } = c.request(Request::GetTask { id }).await else {
        panic!("get_task")
    };
    let wt = PathBuf::from(task.worktree_path.unwrap());
    // Sin smudge: el fichero es el blob tal cual.
    assert_eq!(
        std::fs::read_to_string(wt.join("datos.txt")).unwrap(),
        "uno\n"
    );

    // El bot cambia un `.txt` y la persona mira el diff (índice temporal y `add -A`).
    std::fs::write(wt.join("datos.txt"), "uno\ndos\n").unwrap();
    std::fs::write(wt.join("nuevo.txt"), "nuevo\n").unwrap();
    std::fs::write(wt.join("datos.bin"), "otro\n").unwrap();
    let Reply::TaskDiff { diff } = c.request(Request::TaskDiff { task_id: id }).await else {
        panic!("task_diff")
    };
    assert_eq!(diff.files.len(), 3, "{diff:?}");
    assert_eq!(marks(&marks_dir), Vec::<String>::new(), "task_diff");

    // task_commit_push: ni pre-commit, ni commit-msg, ni pre-push, ni clean.
    let text = c
        .delegate(
            "Pixel",
            format!("/tool task_commit_push {}", json!({"message": "Añade dos"})),
        )
        .await;
    assert!(text.contains("task_commit_push → Commit"), "{text}");
    assert_eq!(marks(&marks_dir), Vec::<String>::new(), "task_commit_push");
    let branch = task.branch.unwrap();
    let remote = dir.0.join("remoto.git");
    assert_eq!(
        git(&remote, &["show", &format!("{branch}:datos.txt")]),
        "uno\ndos"
    );

    daemon.stop().await;
    assert_eq!(marks(&marks_dir), Vec::<String>::new(), "al parar");
}
