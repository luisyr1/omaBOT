use omabot_proto::{Reply, Request, UtilityChoice, UtilityModels, UtilityUse};

use super::{Conn, Res};

const USES: [&str; 8] = [
    "general",
    "explicaciones",
    "resumenes",
    "titulos",
    "memoria",
    "grupos",
    "objetivos",
    "permisos",
];
const HELP: &str = "uso: omabot modelos [auxiliares [USO MOTOR[:MODELO]|ninguno|heredar]]\nConsulta o cambia modelos auxiliares. USO: general, explicaciones, resumenes, titulos, memoria, grupos, objetivos o permisos.";

pub(super) fn help() -> &'static str {
    HELP
}

fn valid(value: &str) -> bool {
    !value.trim().is_empty() && !value.starts_with('-') && !value.chars().any(char::is_control)
}

fn request(args: &[String]) -> Res<Request> {
    match args {
        [] => Ok(Request::GetUtilityModels),
        [usage, choice] => {
            if !valid(usage) || !valid(choice) {
                return Err("argumentos de modelos auxiliares no válidos".into());
            }
            let usage = USES
                .into_iter()
                .zip(UtilityUse::ALL)
                .find(|(alias, usage_kind)| *alias == usage || usage_kind.key() == usage)
                .map(|(_, usage)| usage)
                .ok_or_else(|| format!("uso desconocido. Usos: {}", USES.join(", ")))?;
            let choice = match choice.as_str() {
                "ninguno" => UtilityChoice::None,
                "heredar" => UtilityChoice::Inherit,
                entry => UtilityChoice::Engine {
                    entry: entry.into(),
                },
            };
            Ok(Request::SetUtilityModel { usage, choice })
        }
        _ => Err("uso: omabot modelos auxiliares [USO MOTOR[:MODELO]|ninguno|heredar]".into()),
    }
}

pub(super) fn cmd_auxiliary(args: &[String]) -> Res<()> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let request = request(args)?;
    let Reply::UtilityModels { settings } = Conn::open()?.request(request)? else {
        return Err("el daemon no devolvió los modelos auxiliares".into());
    };
    print!("{}", render(&settings));
    Ok(())
}

fn render(settings: &UtilityModels) -> String {
    let mut out = String::new();
    if let Some(entry) = &settings.environment {
        out.push_str(&format!("Fijado por OMABOT_UTILITY_ENGINE: {entry}\n"));
    }
    for model in &settings.models {
        let usage = UtilityUse::ALL
            .into_iter()
            .zip(USES)
            .find_map(|(usage, alias)| (usage == model.usage).then_some(alias))
            .unwrap_or(model.usage.key());
        let choice = match &model.choice {
            UtilityChoice::Engine { entry } => entry.clone(),
            UtilityChoice::None => "ninguno".into(),
            UtilityChoice::Inherit if model.usage.decides() => "sin elección explícita".into(),
            UtilityChoice::Inherit => "heredar".into(),
        };
        out.push_str(&format!(
            "{usage}: {choice} → {}\n",
            model.effective.as_deref().unwrap_or("ninguno")
        ));
        if let Some(warning) = &model.warning {
            out.push_str(&format!("  {warning}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::UtilityModel;

    #[test]
    fn lists_auxiliary_models_without_arguments() {
        assert!(matches!(request(&[]), Ok(Request::GetUtilityModels)));
    }

    #[test]
    fn maps_auxiliary_aliases_to_exact_uses_and_choices() {
        let entry = "fake:prueba:8b";
        for (alias, expected_usage) in [
            ("general", UtilityUse::General),
            ("explicaciones", UtilityUse::Explanation),
            ("resumenes", UtilityUse::Compaction),
            ("titulos", UtilityUse::Title),
            ("memoria", UtilityUse::Memory),
            ("grupos", UtilityUse::Group),
            ("objetivos", UtilityUse::Goal),
            ("permisos", UtilityUse::Permission),
        ] {
            for (value, expected_choice) in [
                (
                    entry,
                    UtilityChoice::Engine {
                        entry: entry.into(),
                    },
                ),
                ("heredar", UtilityChoice::Inherit),
                ("ninguno", UtilityChoice::None),
            ] {
                let result = request(&[alias.into(), value.into()]).unwrap();
                let Request::SetUtilityModel { usage, choice } = result else {
                    panic!("Se esperaba SetUtilityModel para {alias} {value}");
                };
                assert_eq!(usage, expected_usage, "{alias} {value}");
                assert_eq!(choice, expected_choice, "{alias} {value}");
            }
        }
    }

    #[test]
    fn rejects_invalid_auxiliary_arguments() {
        assert!(request(&["otro".into(), "ninguno".into()]).is_err());
        assert!(request(&["general".into()]).is_err());
        assert!(request(&["general".into(), "heredar".into(), "extra".into()]).is_err());
        for value in [" ", "\u{1b}[31m", "--foo"] {
            assert!(request(&["general".into(), value.into()]).is_err());
            assert!(request(&[value.into(), "heredar".into()]).is_err());
        }
    }

    #[test]
    fn renders_auxiliary_models_without_io() {
        let settings = UtilityModels {
            environment: Some("fake".into()),
            models: vec![UtilityModel {
                usage: UtilityUse::Explanation,
                choice: UtilityChoice::Inherit,
                effective: Some("fake:explicaciones".into()),
                warning: Some("modelo auxiliar no disponible".into()),
            }],
        };
        assert_eq!(
            render(&settings),
            "Fijado por OMABOT_UTILITY_ENGINE: fake\nexplicaciones: heredar → fake:explicaciones\n  modelo auxiliar no disponible\n"
        );
    }
}
