//! `issue_assign` con un token sin `read:user` (#302): `whoami` responde 403 y la asignación
//! usa la cuenta configurada en el complemento; sin cuenta, solo etiqueta y comenta.

mod support;

use omabot_forge::ResourceState;
use omabot_proto::{CAP_DEV, Reply, Request};
use support::{Client, FakeForges, TempDir, TestDaemon, issue, make_coordinator, save_plugin};

#[tokio::test]
async fn assigns_with_the_configured_login_when_whoami_is_forbidden() {
    let dir = TempDir::new("login");
    let forges = FakeForges::default();
    {
        let mut s = forges.0.lock().unwrap();
        s.whoami_forbidden = true;
        for n in [2, 5] {
            s.issues
                .insert(n, issue(n, &["bot-ready"], "", ResourceState::Open));
        }
    }
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    // Pixel trabaja con un complemento que sabe su cuenta; Byte, con uno que no.
    let with_login = save_plugin(&mut c, "Con cuenta", Some("@cuenta-bot")).await;
    let without = save_plugin(&mut c, "Sin cuenta", None).await;
    make_coordinator(&mut c, &[&with_login]).await;
    c.create_bot("Pixel", &[CAP_DEV, &with_login]).await;
    c.create_bot("Byte", &[CAP_DEV, &without]).await;

    let text = c
        .say(r#"/tool issue_assign {"issue":2,"bot":"Pixel"}"#)
        .await;
    assert!(text.contains("asignada a @cuenta-bot"), "{text}");
    assert!(!text.contains("Avisos"), "{text}");

    let text = c
        .say(r#"/tool issue_assign {"issue":5,"bot":"Byte"}"#)
        .await;
    assert!(text.contains("Issue #5 asignada a Byte"), "{text}");
    assert!(!text.contains("Avisos") && !text.contains("@"), "{text}");

    {
        let s = forges.0.lock().unwrap();
        assert_eq!(s.issues[&2].assignees_logins(), ["cuenta-bot"]);
        assert!(s.issues[&2].has_label("en-curso"));
        assert!(s.issues[&5].assignees.is_empty());
        assert!(s.issues[&5].has_label("en-curso"));
        assert_eq!(
            s.comments,
            [
                (2, "La cojo (Pixel)".to_owned()),
                (5, "La coge Byte (omaBOT)".to_owned())
            ]
        );
    }
    daemon.stop().await;
}
