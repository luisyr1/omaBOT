//! Worktrees por el socket (#312): `list_worktrees` y `prune_worktrees` contra un daemon en el
//! propio proceso, con un worktree huérfano con trabajo a medias en `<datos>/worktrees`.

mod support;

use omabot_proto::{PruneKind, Reply, Request};
use support::{Client, FakeForges, TempDir, TestDaemon, git, init_repo};

#[tokio::test]
async fn list_and_prune_over_the_socket_keep_work_safe() {
    let dir = TempDir::new("wt");
    let repo = init_repo(&dir.0);
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let root = daemon.cfg.data_dir.join("worktrees");
    std::fs::create_dir_all(&root).unwrap();

    // Un worktree sin tarea (p. ej. de un setup fallido de una tarea ya borrada) con un
    // commit propio y un cambio sin confirmar, y un directorio que no es de git.
    let orphan = root.join(uuid::Uuid::now_v7().to_string());
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "bot/huerfana",
            &orphan.to_string_lossy(),
        ],
    );
    std::fs::write(orphan.join("nuevo.txt"), "propio\n").unwrap();
    git(&orphan, &["add", "."]);
    git(&orphan, &["commit", "-qm", "propio"]);
    std::fs::write(orphan.join("README.md"), "# Cambiado a medias\n").unwrap();
    let stray = root.join("no-es-git");
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(stray.join("x"), "x").unwrap();

    let mut c = Client::connect(&daemon.cfg).await;
    let Reply::Worktrees { worktrees } = c.request(Request::ListWorktrees).await else {
        panic!("list_worktrees")
    };
    assert_eq!(worktrees.len(), 2, "{worktrees:?}");
    let w = worktrees
        .iter()
        .find(|w| w.branch.as_deref() == Some("bot/huerfana"))
        .expect("el huérfano");
    assert_eq!((w.task_id, w.dirty, w.unpushed), (None, 1, 1));
    assert!(w.size_bytes > 0);
    // Recién tocado: dentro del plazo de inspección.
    assert_eq!(w.prune, PruneKind::Keep);

    // Por defecto, simulacro.
    let Reply::WorktreesPruned { dry_run, actions } = c
        .request(
            serde_json::from_value(serde_json::json!({
                "type": "prune_worktrees", "failed_days": 0
            }))
            .unwrap(),
        )
        .await
    else {
        panic!("prune_worktrees")
    };
    assert!(dry_run);
    let a = actions
        .iter()
        .find(|a| a.branch.as_deref() == Some("bot/huerfana"))
        .unwrap();
    assert_eq!(a.action, PruneKind::Archive);
    assert!(a.branch_kept && a.archive_path.is_none());
    assert!(orphan.exists());

    // De verdad: se archiva el cambio, se borra el worktree y la rama se queda.
    let Reply::WorktreesPruned { dry_run, actions } = c
        .request(Request::PruneWorktrees {
            dry_run: false,
            keep_days: None,
            failed_days: Some(0),
        })
        .await
    else {
        panic!("prune_worktrees")
    };
    assert!(!dry_run);
    let a = actions
        .iter()
        .find(|a| a.branch.as_deref() == Some("bot/huerfana"))
        .unwrap();
    assert_eq!(a.error, None);
    let patch = a.archive_path.clone().expect("parche archivado");
    assert!(
        std::fs::read_to_string(&patch)
            .unwrap()
            .contains("Cambiado a medias")
    );
    assert!(!orphan.exists());
    assert!(git(&repo, &["branch", "--list", "bot/huerfana"]).contains("bot/huerfana"));
    // Lo que no es de git no se toca nunca.
    let kept = actions.iter().find(|a| a.branch.is_none()).unwrap();
    assert_eq!(kept.action, PruneKind::Keep);
    assert!(stray.join("x").exists());

    daemon.stop().await;
}
