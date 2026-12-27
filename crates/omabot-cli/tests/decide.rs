//! `omabot watch --json --detalle` y `omabot decidir` (#92) contra un daemon de verdad con el
//! motor falso. Las preguntas se ponen en su base: así se prueban también las que caducan o
//! cambian entre que se ven y se deciden.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use omabot_proto::{
    ApprovalEffect, ApprovalExplain, ApprovalRisk, BotId, QuestionId, QuickAnswer, now_ms,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

#[path = "support/daemon.rs"]
mod daemon;

struct Lab {
    dir: tempfile::TempDir,
    db: Connection,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    server: Option<std::thread::JoinHandle<()>>,
}

impl Lab {
    fn new() -> Self {
        // El socket Unix tiene un límite corto, incluso si TMPDIR está en el worktree.
        let dir = tempfile::Builder::new()
            .prefix("omad-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path().to_owned();
        let (stop, done) = tokio::sync::oneshot::channel::<()>();
        let (ready, started) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let daemon = daemon::bind_fake(&root, root.join("d.sock"));
                ready.send(()).unwrap();
                daemon.serve(async { drop(done.await) }).await.unwrap();
            });
        });
        started.recv().unwrap();
        let db = Connection::open(dir.path().join("data/omabot.sqlite")).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        Self {
            dir,
            db,
            stop: Some(stop),
            server: Some(server),
        }
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("d.sock")
    }

    fn cli(&self) -> Command {
        cli(&self.socket())
    }

    fn bot(&self) -> BotId {
        self.db
            .query_row("SELECT id FROM bots LIMIT 1", [], |r| r.get::<_, String>(0))
            .unwrap()
            .parse()
            .unwrap()
    }

    fn insert(&self, text: &str, options: &[&str], explain: Option<&ApprovalExplain>) -> String {
        let id = QuestionId::now_v7().to_string();
        self.db
            .execute(
                "INSERT INTO questions (id, bot_id, question, options, urgency, state,
                 created_at_ms, expires_at_ms, on_expiry, approval_action, approval_scope,
                 grantable, audience, explain)
                 VALUES (?1, ?2, ?3, ?4, 'normal', 'pending', ?5, ?6, 'Denegar', ?7, ?8, 0,
                 'human', ?9)",
                params![
                    id,
                    self.bot().to_string(),
                    text,
                    json!(options).to_string(),
                    now_ms(),
                    now_ms() + 600_000,
                    explain.map(|_| "tool:Bash"),
                    explain.map(|e| e.request.clone()),
                    explain.map(|e| json!(e).to_string()),
                ],
            )
            .unwrap();
        id
    }

    fn permission(&self, change: impl FnOnce(&mut ApprovalExplain)) -> String {
        let mut e = ApprovalExplain {
            tool: "Bash".into(),
            request: "ls -lah docs".into(),
            summary: "Enumera el contenido de «docs».".into(),
            effect: Some(ApprovalEffect::Read),
            groupable: true,
            quick: QuickAnswer::Decide,
            ..Default::default()
        };
        change(&mut e);
        self.insert("Quiere usar Bash", &["Permitir", "Denegar"], Some(&e))
    }

    /// La primera línea de `omabot watch --json --detalle`.
    fn frame(&self) -> Value {
        first_frame(&self.socket(), &["watch", "--json", "--detalle"])
    }

    fn card(&self, id: &str) -> Value {
        self.frame()["state"]["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .cloned()
            .unwrap()
    }

    fn decide(&self, card: &Value, choice: &[&str]) -> (Value, i32) {
        run_decide(&self.socket(), card, choice)
    }

    fn stored(&self, id: &str) -> (String, Option<String>, i64) {
        self.db
            .query_row(
                "SELECT state, answer, grantable FROM questions WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    }

    fn is_pending(&self, id: &str) -> bool {
        self.stored(id).0 == "pending"
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

fn cli(socket: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_omabot"));
    c.env("OMABOT_SOCKET", socket);
    c
}

fn first_frame(socket: &Path, args: &[&str]) -> Value {
    let mut watch = cli(socket)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(watch.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    // Al cerrar su salida, la orden acaba sola.
    assert!(watch.wait().unwrap().success());
    serde_json::from_str(&line).unwrap()
}

fn run_decide(socket: &Path, card: &Value, choice: &[&str]) -> (Value, i32) {
    let out = cli(socket)
        .args([
            "decidir",
            card["id"].as_str().unwrap(),
            "--vista",
            card["view"].as_str().unwrap(),
        ])
        .args(choice)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let line = String::from_utf8(out.stdout).unwrap();
    assert_eq!(line.lines().count(), 1, "{line}");
    (
        serde_json::from_str(&line).unwrap(),
        out.status.code().unwrap(),
    )
}

#[test]
fn allows_and_denies_once_through_the_usual_answer() {
    let lab = Lab::new();
    let (yes, no) = (lab.permission(|_| {}), lab.permission(|_| {}));
    let card = lab.card(&yes);
    assert_eq!(
        json!([
            card["kind"],
            card["can"],
            card["action"],
            card["clipped"],
            card["risk"]
        ]),
        json!(["approval", "decide", "ls -lah docs", false, "low"])
    );
    assert_eq!(
        lab.decide(&card, &["permitir"]),
        (json!({"result": "done", "answer": "Permitir"}), 0)
    );
    assert_eq!(
        lab.stored(&yes),
        ("answered".into(), Some("Permitir".into()), 0)
    );
    assert_eq!(
        lab.decide(&lab.card(&no), &["denegar"]),
        (json!({"result": "done", "answer": "Denegar"}), 0)
    );
    assert_eq!(lab.stored(&no).1.as_deref(), Some("Denegar"));

    // Repetirla no cambia nada y cuenta cómo acabó.
    assert_eq!(
        lab.decide(&card, &["denegar"]),
        (json!({"result": "gone", "answer": "Permitir"}), 1)
    );
    assert_eq!(lab.stored(&yes).1.as_deref(), Some("Permitir"));

    // Sin concesiones ni reglas, y con el recibo de cualquier respuesta.
    let permits = lab.cli().args(["permisos"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&permits.stdout).contains("ls -lah docs"));
    let grants: i64 = lab
        .db
        .query_row(
            "SELECT count(*) FROM questions WHERE granted_by IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(grants, 0);
}

#[test]
fn nothing_is_sent_if_it_expired_changed_or_someone_else_decided() {
    let lab = Lab::new();
    let id = lab.permission(|_| {});
    let seen = lab.card(&id);

    // Otro contenido con el mismo id.
    let mut other: Value = lab
        .db
        .query_row("SELECT explain FROM questions WHERE id = ?1", [&id], |r| {
            Ok(serde_json::from_str(&r.get::<_, String>(0)?).unwrap())
        })
        .unwrap();
    other["request"] = json!("cat notas.txt");
    lab.db
        .execute(
            "UPDATE questions SET explain = ?2 WHERE id = ?1",
            params![id, other.to_string()],
        )
        .unwrap();
    for choice in ["permitir", "denegar"] {
        assert_eq!(lab.decide(&seen, &[choice]).0, json!({"result": "changed"}));
        assert!(lab.is_pending(&id));
    }

    // Caducada, aunque el daemon aún no la haya cerrado.
    let seen = lab.card(&id);
    lab.db
        .execute(
            "UPDATE questions SET expires_at_ms = ?2 WHERE id = ?1",
            params![id, now_ms() - 1],
        )
        .unwrap();
    assert_eq!(
        lab.decide(&seen, &["permitir"]),
        (json!({"result": "expired"}), 1)
    );
    assert_ne!(lab.stored(&id).1.as_deref(), Some("Permitir"));

    // Decidida en otro sitio: desde la CLI, como podría ser la app.
    let id = lab.permission(|_| {});
    let seen = lab.card(&id);
    let answered = lab.cli().args(["answer", &id, "Denegar"]).output().unwrap();
    assert!(answered.status.success(), "{answered:?}");
    assert_eq!(
        lab.decide(&seen, &["permitir"]),
        (json!({"result": "gone", "answer": "Denegar"}), 1)
    );
}

#[test]
fn what_belongs_to_the_app_is_shown_but_not_decided() {
    let lab = Lab::new();
    let unknown = lab.permission(|e| {
        e.unclassified = true;
        e.risk = ApprovalRisk::Medium;
    });
    // Preguntas de bots: con opciones, libres o disfrazadas de permiso.
    let color = lab.insert("¿Qué <b>color</b>?", &["Azul", "Verde"], None);
    let title = lab.insert("¿Cómo titulo el informe?", &[], None);
    let disguised = lab.insert("¿Tiro para delante?", &["Permitir", "Denegar"], None);
    for id in [&unknown, &color, &title, &disguised] {
        let card = lab.card(id);
        assert_eq!(card["can"], "open", "{card}");
        for choice in ["permitir", "denegar"] {
            assert_eq!(lab.decide(&card, &[choice]).0, json!({"result": "app"}));
        }
        assert!(lab.is_pending(id));
    }
    let card = lab.card(&color);
    assert_eq!(
        json!([card["action"], card["options"]]),
        json!(["¿Qué <b>color</b>?", ["Azul", "Verde"]])
    );
    assert_eq!(lab.card(&unknown).get("risk"), None);

    // Riesgo alto, recortada o que el puente no deja permitir: solo se puede denegar.
    let high = lab.permission(|e| {
        e.request = "git push origin limpieza".into();
        e.risk = ApprovalRisk::High;
        e.groupable = false;
        e.quick = QuickAnswer::Deny;
    });
    let long = lab.permission(|e| e.request = format!("cat {}", "a/".repeat(2000)));
    let partial = lab.permission(|e| e.quick = QuickAnswer::Deny);
    for (id, clipped) in [(&high, false), (&long, true), (&partial, false)] {
        let card = lab.card(id);
        assert_eq!(
            json!([card["can"], card["clipped"]]),
            json!(["deny", clipped])
        );
        assert_eq!(lab.decide(&card, &["permitir"]).0["result"], "app");
        assert!(lab.is_pending(id));
        assert_eq!(lab.decide(&card, &["denegar"]).0["result"], "done");
    }

    // Lo que guardó una versión que no clasificaba, o un valor de otra futura, se abre en la app.
    let old = lab.permission(|e| e.quick = QuickAnswer::Open);
    assert_eq!(lab.card(&old)["can"], "open");
    lab.db
        .execute(
            "UPDATE questions SET explain = json_set(explain, '$.quick', 'para_siempre') WHERE id = ?1",
            [&old],
        )
        .unwrap();
    assert_eq!(lab.card(&old)["can"], "open");
}

#[test]
fn a_double_press_decides_once() {
    let lab = Lab::new();
    let id = lab.permission(|_| {});
    let card = lab.card(&id);
    let socket = lab.socket();
    let results: Vec<_> = std::thread::scope(|s| {
        ["permitir", "denegar", "permitir", "denegar"]
            .map(|choice| {
                let (card, socket) = (&card, &socket);
                s.spawn(move || run_decide(socket, card, &[choice]).0)
            })
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect()
    });
    let done: Vec<_> = results.iter().filter(|r| r["result"] == "done").collect();
    assert_eq!(done.len(), 1, "{results:?}");
    let answer = lab.stored(&id).1;
    assert_eq!(done[0]["answer"].as_str(), answer.as_deref());
    for r in results.iter().filter(|r| r["result"] != "done") {
        assert_eq!(r["result"], "gone", "{results:?}");
        assert_eq!(r["answer"].as_str(), answer.as_deref());
    }
}

#[test]
fn the_detail_is_opt_in_and_no_daemon_means_nothing_was_sent() {
    let lab = Lab::new();
    let id = lab.permission(|e| e.request = "ls carpeta-privada".into());
    let card = lab.card(&id);
    let plain = first_frame(&lab.socket(), &["watch", "--json"]);
    assert!(plain["state"].get("cards").is_none());
    assert!(plain["state"].get("recent_messages").is_none());
    assert!(!plain.to_string().contains("carpeta-privada"));

    let away = lab.dir.path().join("nadie.sock");
    assert_eq!(
        run_decide(&away, &card, &["permitir"]),
        (json!({"result": "offline"}), 1)
    );
    assert!(lab.is_pending(&id));
}
