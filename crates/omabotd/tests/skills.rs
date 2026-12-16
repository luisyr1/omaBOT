//! Skills `SKILL.md` de extremo a extremo (#190): por el protocolo, con el motor falso y las
//! herramientas reales (motor → `omabotd mcp` → socket). Criterio de aceptación: una skill con
//! el formato de las de Hermes Agent se importa, se activa en un bot y el bot la usa.

mod support;

use omabot_proto::{
    Bot, BotSpec, CAP_COORDINATION, CAP_SKILLS, Reply, Request, SkillSource, SuggestionKind,
};
use support::{Client, FakeForges, TempDir, TestDaemon};

/// Skill con el formato de las de Hermes Agent (frontmatter con `version`, `author`, `license`
/// y `metadata` anidado). Contenido inventado para la prueba.
const HERMES_STYLE: &str = "---
name: notas-de-reunion
description: Resume una reunión en decisiones, tareas y dudas abiertas.
version: 1.0.0
author: Ejemplo
license: MIT
metadata:
  hermes:
    tags: [Productividad]
---

# Notas de reunión

1. Lee la transcripción entera.
2. Saca las decisiones, cada una en una línea.
";

async fn front(c: &mut Client) -> Bot {
    let Reply::Bots { bots } = c.request(Request::ListBots).await else {
        panic!("list_bots")
    };
    bots.into_iter()
        .find(|b| b.is_front)
        .expect("bot principal")
}

async fn set_caps(c: &mut Client, bot: &Bot, caps: &[&str]) -> Bot {
    let spec = BotSpec {
        template: bot.template.clone(),
        is_front: bot.is_front,
        engine: Some(bot.engine.clone()),
        model: bot.model.clone(),
        soul: bot.soul.clone(),
        instructions: bot.instructions.clone(),
        workdir: bot.workdir.clone(),
        mascot: bot.mascot.clone(),
        capabilities: caps.iter().map(|c| c.to_string()).collect(),
        ..BotSpec::new(bot.name.clone())
    };
    match c.request(Request::UpdateBot { id: bot.id, spec }).await {
        Reply::Bot { bot } => bot,
        other => panic!("update_bot: {other:?}"),
    }
}

#[tokio::test]
async fn a_hermes_skill_is_imported_activated_and_used_by_a_fake_bot() {
    let dir = TempDir::new("skills");
    let d = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = Client::connect(&d.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let coordi = front(&mut c).await;
    let coordi = set_caps(&mut c, &coordi, &[CAP_COORDINATION, CAP_SKILLS]).await;

    // Importar la carpeta de la skill, con un script de apoyo que no se ejecuta.
    let src = dir.0.join("hermes").join("notas-de-reunion");
    std::fs::create_dir_all(src.join("scripts")).unwrap();
    std::fs::write(src.join("SKILL.md"), HERMES_STYLE).unwrap();
    std::fs::write(
        src.join("scripts").join("limpiar.sh"),
        "#!/bin/sh\nexit 1\n",
    )
    .unwrap();
    let Reply::Skill { skill } = c
        .request(Request::ImportSkill {
            path: src.display().to_string(),
            name: None,
            overwrite: false,
        })
        .await
    else {
        panic!("import_skill")
    };
    assert_eq!(skill.info.name, "notas-de-reunion");
    assert_eq!(skill.info.source, SkillSource::Library);
    assert_eq!(skill.info.license.as_deref(), Some("MIT"));
    assert_eq!(skill.info.files, ["scripts/limpiar.sh"]);
    assert!(matches!(
        c.request(Request::ListSkills { bot_id: Some(coordi.id) }).await,
        Reply::Skills { skills } if skills.iter().any(|s| s.name == "notas-de-reunion" && !s.active)
    ));
    #[cfg(target_os = "linux")]
    assert!(matches!(
        c.request(Request::GetSkill {
            name: "notas-de-reunion".into(),
            file: Some("scripts/limpiar.sh".into()),
        }).await,
        Reply::Skill { skill } if skill.file.as_deref() == Some("scripts/limpiar.sh")
            && skill.file_content.as_deref() == Some("#!/bin/sh\nexit 1\n")
    ));
    // Una ruta relativa no vale.
    assert!(matches!(
        c.request(Request::ImportSkill {
            path: "hermes".into(),
            name: None,
            overwrite: false
        })
        .await,
        Reply::Error { .. }
    ));

    // Sin activarla, el bot no la ve.
    let text = c.say("/system").await;
    assert!(!text.contains("# Skills"), "{text}");

    let Reply::Skills { skills } = c
        .request(Request::SetBotSkills {
            bot_id: coordi.id,
            skills: vec!["notas-de-reunion".into()],
        })
        .await
    else {
        panic!("set_bot_skills")
    };
    assert!(
        skills
            .iter()
            .any(|s| s.name == "notas-de-reunion" && s.active)
    );

    // El índice va en su prompt de sistema y carga el cuerpo con `skill_read`.
    let text = c.say("/system").await;
    assert!(text.contains("# Skills"), "{text}");
    assert!(
        text.contains("`notas-de-reunion`: Resume una reunión en decisiones"),
        "{text}"
    );
    assert!(!text.contains("Saca las decisiones"), "{text}");
    let text = c
        .say(r#"/tool skill_read {"name":"notas-de-reunion"}"#)
        .await;
    assert!(text.contains("skill_read → # Notas de reunión"), "{text}");
    assert!(text.contains("Saca las decisiones"), "{text}");
    assert!(text.contains("scripts/limpiar.sh"), "{text}");

    // `@nombre` en el mensaje de la persona: la skill va entera con el mensaje.
    let text = c.say("Resume la reunión con @notas-de-reunion").await;
    assert!(text.contains("<skill name=\"notas-de-reunion\">"), "{text}");

    // Propone una skill: tarjeta; al aceptarla, se guarda y se le activa.
    let text = c
        .say(
            r#"/tool skill_propose {"name":"acta-breve","description":"Acta de una reunión en cinco líneas","body":"1. Fecha.\n2. Decisiones."}"#,
        )
        .await;
    assert!(text.contains("skill_propose → Propuesta"), "{text}");
    let Reply::Suggestions { suggestions } =
        c.request(Request::ListSuggestions { all: false }).await
    else {
        panic!("list_suggestions")
    };
    let card = suggestions
        .iter()
        .find(|s| s.kind == SuggestionKind::Skill)
        .expect("tarjeta de skill");
    assert!(matches!(
        c.request(Request::GetSkill {
            name: "acta-breve".into(),
            file: None,
        })
        .await,
        Reply::Error { .. }
    ));
    let reply = c.request(Request::AcceptSuggestion { id: card.id }).await;
    assert!(matches!(reply, Reply::Suggestion { .. }), "{reply:?}");
    let Reply::Skills { skills } = c
        .request(Request::ListSkills {
            bot_id: Some(coordi.id),
        })
        .await
    else {
        panic!("list_skills")
    };
    let active: Vec<&str> = skills
        .iter()
        .filter(|s| s.active)
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(active, ["acta-breve", "notas-de-reunion"]);

    // Borrarla la saca de la biblioteca y del bot.
    assert!(matches!(
        c.request(Request::DeleteSkill {
            name: "notas-de-reunion".into()
        })
        .await,
        Reply::Done
    ));
    let text = c.say("/system").await;
    assert!(!text.contains("notas-de-reunion"), "{text}");
    d.stop().await;
}

#[tokio::test]
async fn teaching_from_a_transcript_waits_for_approval_and_only_then_indexes_the_skill() {
    use omabot_proto::{ErrorCode, SearchScope, SkillLesson, SuggestionState};

    let dir = TempDir::new("teach");
    let d = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = Client::connect(&d.cfg).await;
    c.request(Request::Subscribe { after_seq: None }).await;
    let bot = front(&mut c).await;
    let reply_id = c
        .send("Transcripción: acordamos revisar el inventario. Redacta el acta.")
        .await;
    c.wait_done(reply_id).await;

    let source = SkillLesson::Conversation {
        message_id: reply_id,
    };
    let Reply::Suggestion { suggestion } = c.request(Request::LearnSkill { source }).await else {
        panic!("no se pudo proponer el borrador");
    };
    assert_eq!(suggestion.state, SuggestionState::Pending);
    assert_eq!(suggestion.bot_id, bot.id);
    let skill = suggestion.skill.as_ref().unwrap();
    let name = skill.name.clone();
    assert!(skill.description.contains("cuando"));
    for section in ["## Pasos", "## Herramientas", "## Comprobaciones"] {
        assert!(skill.body.contains(section));
    }
    let file = d.cfg.data_dir.join("skills").join(&name).join("SKILL.md");
    assert!(!file.exists());
    let search = Request::Search {
        query: "Enumera decisiones".into(),
        scope: SearchScope::Skills,
        channel: None,
        limit: None,
    };
    assert!(matches!(
        c.request(search.clone()).await,
        Reply::SearchResults { hits, .. } if hits.is_empty()
    ));
    assert!(matches!(
        c.request(Request::SetBotSkills {
            bot_id: bot.id,
            skills: vec![name.clone()]
        })
        .await,
        Reply::Error {
            code: ErrorCode::NotFound,
            ..
        }
    ));
    assert!(matches!(
        c.request(Request::AcceptSuggestion { id: suggestion.id }).await,
        Reply::Suggestion { suggestion } if suggestion.state == SuggestionState::Accepted
    ));
    let raw = std::fs::read_to_string(file).unwrap();
    assert!(raw.starts_with(&format!("---\nname: {name}\ndescription: \"")));
    assert!(raw.contains("\n---\n\n## Pasos"));
    assert!(matches!(
        c.request(Request::GetSkill { name: name.clone(), file: None }).await,
        Reply::Skill { skill: saved } if saved.info.description == skill.description && saved.body == skill.body
    ));
    assert!(matches!(
        c.request(Request::ListSkills { bot_id: Some(bot.id) }).await,
        Reply::Skills { skills } if skills.iter().any(|s| s.name == name && s.active)
    ));
    assert!(matches!(
        c.request(search).await,
        Reply::SearchResults { hits, .. } if hits.len() == 1
    ));
    d.stop().await;
}
