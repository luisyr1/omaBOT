//! Punto previo al turno real (motor falso) y restauración confirmada por el socket.
mod support;

use omabot_proto::{CAP_DEV, CheckpointKind, Reply, Request, TimelineItem};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::PathBuf,
    time::Duration,
};
use support::{
    Client, FakeForges, TempDir, TestDaemon, git, init_repo, make_coordinator, uuid_after,
};

async fn start_developer(
    c: &mut Client,
    daemon: &TestDaemon,
    repo: &std::path::Path,
) -> (uuid::Uuid, PathBuf) {
    c.request(Request::Subscribe { after_seq: None }).await;
    make_coordinator(c, &[]).await;
    c.create_bot("Pixel", &[CAP_DEV]).await;
    let text = c
        .say(&format!(
            "/tool task_create {}",
            json!({"title":"Saludo", "assigned_bot":"Pixel"})
        ))
        .await;
    let task_id = uuid_after(&text, "Tarea ");
    // Reutiliza un worktree ordinario incluso si la máquina admite btrfs.
    let wt_root = daemon.cfg.data_dir.join("worktrees");
    fs::create_dir_all(&wt_root).unwrap();
    let plain = wt_root.join(task_id.to_string());
    git(
        repo,
        &[
            "worktree",
            "add",
            "-qb",
            "bot-prueba",
            plain.to_str().unwrap(),
        ],
    );
    let text = c
        .say(&format!(
            "/tool task_start {}",
            json!({"task_id":task_id, "repo_path":repo})
        ))
        .await;
    assert!(text.contains("worktree"), "{text}");
    let Reply::Task { task } = c.request(Request::GetTask { id: task_id }).await else {
        panic!("no se pudo leer la tarea")
    };
    (task_id, PathBuf::from(task.worktree_path.unwrap()))
}

#[tokio::test]
async fn restores_worktree_contents_without_touching_git_or_external_files() {
    let dir = TempDir::new("puntos");
    let repo = init_repo(&dir.0);
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |cfg| {
        cfg.checkpoint.max_bytes = 1024 * 1024;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    let (task_id, wt) = start_developer(&mut c, &daemon, &repo).await;
    let other_wt = dir.0.join("otro-worktree");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-qb",
            "otra-rama",
            other_wt.to_str().unwrap(),
        ],
    );
    fs::write(other_wt.join("README.md"), "cambio del otro worktree\n").unwrap();
    fs::write(other_wt.join("solo-otro"), "conservar\n").unwrap();
    let other_status = git(&other_wt, &["status", "--porcelain"]);
    let main_refs = git(&repo, &["show-ref"]);
    let outside = dir.0.join("fuera");
    fs::write(&outside, "no tocar").unwrap();
    fs::write(wt.join("README.md"), "versión previa\n").unwrap();
    fs::write(wt.join(".gitignore"), "ignorado\ntarget/\n*.local\n").unwrap();
    fs::write(
        wt.join(".gitattributes"),
        "* text eol=lf filter=lfs ident\n",
    )
    .unwrap();
    fs::create_dir(wt.join("target")).unwrap();
    let big = fs::File::create(wt.join("target/caché")).unwrap();
    big.set_len(74 * 1024 * 1024 * 1024).unwrap();
    let original_ino = big.metadata().unwrap().ino();
    fs::create_dir(wt.join("mixto")).unwrap();
    fs::write(wt.join("mixto/documento"), "anterior\r\n").unwrap();
    fs::write(wt.join("seguido.local"), "seguido previo\n").unwrap();
    git(&wt, &["add", "-f", "seguido.local"]);
    fs::write(wt.join("ignorado"), [0, 7, 255]).unwrap();
    fs::write(wt.join("luego"), b"original").unwrap();
    fs::write(wt.join("ejecutable"), "original\n").unwrap();
    fs::set_permissions(wt.join("ejecutable"), fs::Permissions::from_mode(0o751)).unwrap();
    fs::hard_link(wt.join("ejecutable"), wt.join("enlace duro")).unwrap();
    fs::create_dir(wt.join("vacío")).unwrap();
    symlink(&outside, wt.join("enlace externo")).unwrap();
    c.delegate("Pixel", "Haz el turno de prueba.".into()).await;
    let Reply::Checkpoints { checkpoints } = c.request(Request::ListCheckpoints { task_id }).await
    else {
        panic!("no se pudieron listar los puntos")
    };
    assert_eq!(checkpoints.len(), 1);
    let point = &checkpoints[0];
    assert_eq!(point.kind, CheckpointKind::Git);
    let checkpoint_id = point.id;

    fs::write(wt.join("README.md"), "edición posterior\n").unwrap();
    git(&wt, &["add", "README.md"]);
    let head = git(&wt, &["rev-parse", "HEAD"]);
    let index = PathBuf::from(git(
        &wt,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    ));
    let index = (index.clone(), fs::read(&index).unwrap());
    for name in ["ejecutable", "enlace duro", "enlace externo"] {
        fs::remove_file(wt.join(name)).unwrap();
    }
    fs::remove_dir(wt.join("vacío")).unwrap();
    fs::write(wt.join("nuevo"), "quitar\n").unwrap();
    fs::write(wt.join("mixto/cache.local"), "conservar\n").unwrap();
    fs::write(wt.join("mixto/documento"), "posterior\n").unwrap();
    fs::write(wt.join("seguido.local"), "seguido posterior\n").unwrap();
    fs::write(wt.join("ignorado"), "ignorado posterior").unwrap();
    fs::write(wt.join(".gitignore"), "ignorado\ntarget/\n*.local\nluego\n").unwrap();
    fs::write(wt.join("luego"), b"protegido por la regla nueva").unwrap();
    fs::write(wt.join("enlace externo"), "sustituto\n").unwrap();

    let preview = Request::PreviewCheckpoint {
        task_id,
        checkpoint_id,
    };
    let Reply::CheckpointPreview {
        token,
        diff,
        truncated,
    } = c.request(preview.clone()).await
    else {
        panic!("no se pudo calcular la vista previa")
    };
    assert!(!truncated);
    assert!(
        diff.contains("-edición posterior") && diff.contains("+versión previa"),
        "{diff}"
    );
    assert!(
        !diff.contains("cache.local")
            && !diff.contains("ignorado posterior")
            && !diff.contains("target/caché")
    );
    assert!(wt.join("nuevo").exists(), "la vista previa no escribe");

    let restore = |token| Request::RestoreCheckpoint {
        task_id,
        checkpoint_id,
        token,
    };
    fs::write(wt.join("nuevo"), "no sale en el diff anterior\n").unwrap();
    assert!(matches!(
        c.request(restore(token)).await,
        Reply::Error { .. }
    ));
    assert!(wt.join("nuevo").exists());
    // Un fichero del punto no puede reemplazar un directorio con ignorados,
    // ni dejar cambios a medias en otras rutas.
    fs::create_dir(wt.join("ejecutable")).unwrap();
    fs::write(wt.join("ejecutable/cache.local"), b"no tocar").unwrap();
    fs::write(wt.join("ejecutable/visible"), b"reponer si falla").unwrap();
    let Reply::CheckpointPreview { token, .. } = c.request(preview.clone()).await else {
        panic!("falta vista previa")
    };
    assert!(matches!(
        c.request(restore(token)).await,
        Reply::Error { .. }
    ));
    assert_eq!(
        fs::read(wt.join("ejecutable/cache.local")).unwrap(),
        b"no tocar"
    );
    assert_eq!(
        fs::read(wt.join("ejecutable/visible")).unwrap(),
        b"reponer si falla"
    );
    assert_eq!(
        fs::read(wt.join("README.md")).unwrap(),
        b"edici\xc3\xb3n posterior\n"
    );
    fs::remove_dir_all(wt.join("ejecutable")).unwrap();
    let Reply::CheckpointPreview { token, .. } = c.request(preview.clone()).await else {
        panic!("falta vista previa")
    };
    // Con algo protegido sin reponer de una orden encerrada (#1765), ni se mira ni se restaura.
    #[cfg(target_os = "linux")]
    {
        use omabotd::confined_tickets::{self as tickets, Order};
        let order = Order {
            worktree: wt.clone(),
            git: None,
            order: "true".into(),
            explain: false,
        };
        let ticket = tickets::issue(&tickets::root(&daemon.cfg.data_dir), order).unwrap();
        fs::rename(ticket.join("order.json"), ticket.join("taken.json")).unwrap();
        fs::write(ticket.join("before"), "estropeada").unwrap();
        for request in [preview.clone(), restore(token.clone())] {
            let reply = c.request(request).await;
            assert!(
                matches!(&reply, Reply::Error { message, .. } if message.contains("protegidos")),
                "{reply:?}"
            );
        }
        assert!(wt.join("nuevo").exists());
        fs::remove_dir_all(ticket).unwrap();
    }
    fs::write(wt.join("ignorado"), "editado tras la vista previa").unwrap();
    assert!(matches!(
        c.request(restore(token)).await,
        Reply::CheckpointRestored { .. }
    ));
    let Reply::Receipts { receipts, .. } = c
        .request(Request::ListReceipts {
            before: None,
            after: None,
            through: None,
        })
        .await
    else {
        panic!("faltan recibos de restauración")
    };
    assert!(receipts.iter().any(|r| r.content.action == "restauracion"
        && r.content.outcome == "completada"
        && r.content.reference == Some(checkpoint_id)
        && r.content.task_id == Some(task_id)));

    assert_eq!(
        fs::read_to_string(wt.join("README.md")).unwrap(),
        "versión previa\n"
    );
    assert_eq!(
        fs::read(wt.join("ignorado")).unwrap(),
        b"editado tras la vista previa"
    );
    assert_eq!(
        fs::read(wt.join("luego")).unwrap(),
        b"protegido por la regla nueva"
    );
    let large = fs::metadata(wt.join("target/caché")).unwrap();
    assert_eq!(large.ino(), original_ino);
    assert_eq!(large.len(), 74 * 1024 * 1024 * 1024);
    assert_eq!(
        fs::read(wt.join("mixto/cache.local")).unwrap(),
        b"conservar\n"
    );
    assert_eq!(
        fs::read(wt.join("mixto/documento")).unwrap(),
        b"anterior\r\n"
    );
    assert_eq!(
        fs::read(wt.join("seguido.local")).unwrap(),
        b"seguido previo\n"
    );
    let executable = fs::metadata(wt.join("ejecutable")).unwrap();
    assert_eq!(executable.mode() & 0o777, 0o751);
    assert_eq!(
        executable.ino(),
        fs::metadata(wt.join("enlace duro")).unwrap().ino()
    );
    assert_eq!(fs::read_link(wt.join("enlace externo")).unwrap(), outside);
    assert_eq!(fs::read_to_string(outside).unwrap(), "no tocar");
    assert!(wt.join("vacío").is_dir() && !wt.join("nuevo").exists());
    assert_eq!(fs::read(index.0).unwrap(), index.1);
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&repo, &["show-ref"]), main_refs);
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    assert_eq!(
        fs::read_to_string(other_wt.join("README.md")).unwrap(),
        "cambio del otro worktree\n"
    );
    assert_eq!(
        fs::read_to_string(other_wt.join("solo-otro")).unwrap(),
        "conservar\n"
    );
    assert_eq!(git(&other_wt, &["status", "--porcelain"]), other_status);

    let text = c
        .say(&format!(
            "/tool task_update {}",
            json!({"task_id":task_id, "state":"cancelled"})
        ))
        .await;
    assert!(text.contains("Actualizada"), "{text}");
    // El paso de disco también reconcilia cierres pendientes, incluso tras reiniciar.
    c.request(Request::DiskStatus { breakdown: false }).await;
    assert!(
        !daemon
            .cfg
            .data_dir
            .join("worktrees/.checkpoints")
            .join(task_id.to_string())
            .exists()
    );
    daemon.stop().await;
}

async fn assert_turn_skips_checkpoint(max_bytes: u64, timeout: Duration, reason: &str) {
    let dir = TempDir::new("puntos-limite");
    let repo = init_repo(&dir.0);
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |cfg| {
        cfg.checkpoint.max_bytes = max_bytes;
        cfg.checkpoint.timeout = timeout;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    let (task_id, wt) = start_developer(&mut c, &daemon, &repo).await;
    fs::write(wt.join("incluido"), "ocupa bytes").unwrap();
    let result = c.delegate("Pixel", "Haz el turno sin punto.".into()).await;
    assert!(result.contains("Haz el turno sin punto."), "{result}");
    assert!(matches!(
        c.request(Request::ListCheckpoints { task_id }).await,
        Reply::Checkpoints { checkpoints } if checkpoints.is_empty()
    ));
    let Reply::Timeline { entries, .. } = c
        .request(Request::TaskTimeline {
            task_id,
            limit: None,
            before: None,
        })
        .await
    else {
        panic!("falta la línea de tiempo de la tarea")
    };
    assert!(
        entries
            .iter()
            .any(|e| matches!(&e.item, TimelineItem::Note { text }
        if text.contains("arranca sin punto de control") && text.contains(reason)))
    );
    daemon.stop().await;
}

#[tokio::test]
async fn size_limit_does_not_block_the_developer_turn() {
    assert_turn_skips_checkpoint(1, Duration::from_secs(10), "tamaño").await;
}

#[tokio::test]
async fn time_limit_does_not_block_the_developer_turn() {
    assert_turn_skips_checkpoint(u64::MAX, Duration::ZERO, "tiempo").await;
}

#[tokio::test]
async fn required_checkpoint_blocks_the_turn_if_the_limit_is_reached() {
    let dir = TempDir::new("puntos-obligatorio");
    let repo = init_repo(&dir.0);
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |cfg| {
        cfg.checkpoint.max_bytes = 1;
        cfg.checkpoint.required = true;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    let (task_id, wt) = start_developer(&mut c, &daemon, &repo).await;
    let args = json!({"bot": "Pixel", "prompt": "/write señal no debe escribirse"});
    let text = c.say(&format!("/tool bot_send {args}")).await;
    let id = uuid_after(&text, "Turno: ");
    let result = c
        .say(&format!(
            r#"/tool bot_await_turn {{"turn_id":"{id}","timeout_s":8}}"#
        ))
        .await;
    assert!(
        result.contains("No se inició el turno") && result.contains("tamaño"),
        "{result}"
    );
    assert!(!wt.join("señal").exists());
    assert!(matches!(
        c.request(Request::ListCheckpoints { task_id }).await,
        Reply::Checkpoints { checkpoints } if checkpoints.is_empty()
    ));
    daemon.stop().await;
}
