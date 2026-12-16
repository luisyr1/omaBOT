const DEVELOPMENT: &str = "development";

/// Origen Git de `[updates]`. Cada clave omitida conserva su valor de desarrollo.
/// Se admite HTTPS con puerto opcional. En rutas y ramas se aceptan letras y
/// dígitos ASCII, puntos, guiones, guiones bajos y barras entre componentes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateSettings {
    pub channel: &'static str,
    pub url: String,
    pub branch: String,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            channel: DEVELOPMENT,
            url: "https://github.com/luisyr1/omaBOT.git".into(),
            branch: "main".into(),
        }
    }
}

impl UpdateSettings {
    // Los errores son constantes para no reproducir valores ni claves desconocidas.
    pub(super) fn parse(value: &toml::Value) -> Result<Option<Self>, &'static str> {
        let table = value.as_table().ok_or("se espera una tabla")?;
        if table.is_empty() {
            return Ok(None);
        }
        let mut settings = Self::default();
        for (key, value) in table {
            match key.as_str() {
                "channel" => match value.as_str() {
                    Some(DEVELOPMENT) => {}
                    Some("production") => return Err("el canal de producción está desactivado"),
                    _ => return Err("channel debe ser «development»"),
                },
                "url" => {
                    settings.url = value
                        .as_str()
                        .filter(|url| valid_url(url))
                        .ok_or("url debe ser una URL HTTPS de repositorio sin credenciales")?
                        .into();
                }
                "branch" => {
                    settings.branch = value
                        .as_str()
                        .filter(|branch| valid_branch(branch))
                        .ok_or("branch debe ser un nombre de rama válido")?
                        .into();
                }
                _ => return Err("campo no admitido"),
            }
        }
        Ok(Some(settings))
    }
}

// Subconjunto explícito de HTTPS: servidor, puerto opcional y ruta de repositorio.
// No se admiten datos de usuario, escapes, parámetros ni fragmentos.
fn valid_url(url: &str) -> bool {
    let Some((authority, path)) = url.strip_prefix("https://").and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    let host = if let Some((host, port)) = authority.split_once(':') {
        if port.starts_with('+') || port.parse::<std::num::NonZeroU16>().is_err() {
            return false;
        }
        host
    } else {
        authority
    };
    valid_host(host)
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && valid_part(part))
}

fn valid_host(host: &str) -> bool {
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return host.parse::<std::net::Ipv4Addr>().is_ok();
    }
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn valid_part(part: &str) -> bool {
    part.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn valid_branch(branch: &str) -> bool {
    branch != "HEAD"
        && !branch.starts_with('-')
        && !branch.ends_with('.')
        && !branch.contains("..")
        && branch.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with(".lock")
                && valid_part(part)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileSettings, Settings, parse, resolve};

    #[test]
    fn missing_and_legacy_config_use_development() {
        let defaults = resolve(FileSettings::default(), |_| None).unwrap().updates;
        assert_eq!(defaults.channel, "development");
        assert_eq!(
            defaults.url,
            "https://github.com/luisyr1/omaBOT.git"
        );
        assert_eq!(defaults.branch, "main");

        let old = parse("history_limit = 37\n[max_concurrent_turns_by_engine]\nfake = 3").unwrap();
        let settings = resolve(old, |_| None).unwrap();
        assert_eq!(settings.history_limit.value, 37);
        assert_eq!(settings.turn_limits.for_engine("fake"), 3);
        assert_eq!(settings.updates, defaults);
    }

    #[test]
    fn updates_can_be_the_only_setting_and_override_individual_defaults() {
        let config = "[updates]\nurl = 'https://forge.example:8443/team/test.git'";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, config).unwrap();
        Settings::validate_file(&path).unwrap();
        let settings = resolve(parse(config).unwrap(), |_| None).unwrap();
        assert_eq!(
            settings.updates.url,
            "https://forge.example:8443/team/test.git"
        );
        assert_eq!(settings.updates.channel, "development");
        assert_eq!(settings.updates.branch, "main");

        let file =
            parse("[updates]\nchannel = 'development'\nbranch = 'release/v1.2-rc_1'").unwrap();
        let updates = resolve(file, |_| None).unwrap().updates;
        assert_eq!(updates.branch, "release/v1.2-rc_1");
        assert_eq!(updates.url, UpdateSettings::default().url);
        assert!(!parse("[updates]").unwrap().has_any_setting());
    }

    #[test]
    fn rejects_invalid_origins_and_branches() {
        for url in [
            "",
            "file:///test",
            "http://forge.example/repo",
            "https:///repo",
            "https://forge.example",
            "https://forge.example:65536/repo",
            "https://forge.example:0/repo",
            "https://192.0.2.999/repo",
            "https://forge..example/repo",
            "https://forge.example/../repo",
            "https://forge.example/repo#ref",
            "https://forge.example/repo?x=1",
            "https://user%40forge.example/repo",
            "https://forge.example/re po",
        ] {
            assert!(!valid_url(url), "{url}");
        }
        for branch in [
            "", "HEAD", "-option", "/main", "a//b", "a/", "a..b", "a/.b", "a.", "a.lock/b", "a b",
            "a:b", "a@{1}", "a~1", "a\\b", "a*",
        ] {
            assert!(!valid_branch(branch), "{branch}");
        }
    }

    #[test]
    fn rejects_production_and_never_echoes_untrusted_input() {
        let err = parse("[updates]\nchannel = 'production'").err().unwrap();
        assert!(err.contains("desactivado"));
        for entry in [
            "url = 'https://ficticio@forge.example/repo.git'",
            "url = 'https://user:ficticio@forge.example/repo.git'",
            "url = ['ficticio']",
            "branch = 'ficticio..main'",
            "branch = 42",
            "channel = 'ficticio'",
            "channel = false",
            "ficticio = 1",
        ] {
            let err = parse(&format!("[updates]\n{entry}")).err().unwrap();
            assert!(err.contains("campo updates"), "{err}");
            assert!(!err.contains("ficticio"), "{err}");
        }
        assert!(parse("updates = 'ficticio'").is_err());
    }
}
