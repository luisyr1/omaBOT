//! Configuración aislada de las CLI de cada bot (#372).
//!
//! Claude Code y Codex leen de su carpeta de configuración (`~/.claude`, `~/.codex`) los
//! ajustes, hooks, servidores MCP, skills, plugins y el `CLAUDE.md`/`AGENTS.md` globales de la
//! persona. Un bot aislado corre su CLI con una carpeta propia (`CLAUDE_CONFIG_DIR`,
//! `CODEX_HOME`) en la que solo hay un **enlace** a las credenciales de la persona: la sesión
//! (login) sigue siendo la misma, pero no ve nada más. Las transcripciones y sesiones del
//! motor quedan también en esa carpeta.
//!
//! Los demás motores no tienen configuración personal que aislar (las API) o no se sabe
//! aislarla aún (Grok, ACP): con ellos no cambia nada.

use std::io;
use std::path::{Path, PathBuf};

use crate::{ENGINE_CLAUDE, ENGINE_CODEX, ENGINE_CODEX_APP};

#[cfg(target_os = "linux")]
mod grok;

/// Variable de entorno con la carpeta de configuración de la CLI de `engine`, si sabe aislarse.
pub fn home_var(engine: &str) -> Option<&'static str> {
    match engine {
        ENGINE_CLAUDE => Some("CLAUDE_CONFIG_DIR"),
        ENGINE_CODEX | ENGINE_CODEX_APP => Some("CODEX_HOME"),
        _ => None,
    }
}

/// ¿Sabe omaBOT aislar la configuración personal de la CLI de `engine`?
pub fn supports_isolation(engine: &str) -> bool {
    home_var(engine).is_some()
}

/// Subcarpeta de la carpeta aislada de un bot para `engine` (Codex por `exec` y por
/// app-server comparten la suya, como comparten `~/.codex`).
fn subdir(engine: &str) -> Option<&'static str> {
    match engine {
        ENGINE_CLAUDE => Some("claude"),
        ENGINE_CODEX | ENGINE_CODEX_APP => Some("codex"),
        _ => None,
    }
}

/// Ficheros de credenciales que se enlazan desde la carpeta de la persona.
fn credential_files(engine: &str) -> &'static [&'static str] {
    match engine {
        ENGINE_CLAUDE => &[".credentials.json"],
        ENGINE_CODEX | ENGINE_CODEX_APP => &["auth.json"],
        _ => &[],
    }
}

/// Carpeta de configuración de la persona para `engine`: la de la variable de entorno del
/// daemon (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`) o la de siempre en `$HOME`.
pub fn personal_home(engine: &str) -> Option<PathBuf> {
    let var = home_var(engine)?;
    if let Some(dir) = std::env::var_os(var).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = PathBuf::from(std::env::var_os("HOME").filter(|v| !v.is_empty())?);
    Some(home.join(match engine {
        ENGINE_CLAUDE => ".claude",
        _ => ".codex",
    }))
}

/// Carpeta aislada para `engine` dentro de `root` (la del bot), sin crearla.
pub fn isolated_dir(root: &Path, engine: &str) -> Option<PathBuf> {
    subdir(engine).map(|s| root.join(s))
}

/// Crea la carpeta de la CLI sin tocar aún las credenciales.
pub fn prepare_directory(root: &Path, engine: &str) -> io::Result<Option<PathBuf>> {
    let Some(dir) = isolated_dir(root, engine) else {
        return Ok(None);
    };
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(Some(dir))
}

/// Reconcilia la sesión compartida justo antes de lanzar la CLI. Con autenticación por
/// entorno se quita solo el enlace compartido, sin tocar las credenciales de la persona.
pub fn reconcile(
    dir: &Path,
    engine: &str,
    personal: Option<&Path>,
    use_env: bool,
) -> io::Result<()> {
    let Some(personal) = personal else {
        return Ok(());
    };
    for name in credential_files(engine) {
        let source = std::path::absolute(personal)?.join(name);
        let target = std::path::absolute(dir)?.join(name);
        if source != target {
            reconcile_file(engine, &source, &target, use_env)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn reconcile_file(engine: &str, source: &Path, target: &Path, use_env: bool) -> io::Result<()> {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};

    fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
        match fs::symlink_metadata(path) {
            Ok(meta) => Ok(Some(meta)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn invalid(message: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, message)
    }

    fn read(path: &Path) -> io::Result<Vec<u8>> {
        use std::io::Read;
        // No seguir enlaces ni bloquear al abrir FIFOs. Solo se aceptan ficheros ordinarios.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(invalid("las credenciales no son un fichero ordinario"));
        }
        let mut bytes = Vec::new();
        file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > 1024 * 1024 {
            return Err(invalid("el fichero de credenciales excede 1 MiB"));
        }
        Ok(bytes)
    }

    let parent = source
        .parent()
        .ok_or_else(|| invalid("falta la carpeta de las credenciales personales"))?;
    let target_parent = target
        .parent()
        .ok_or_else(|| invalid("falta la carpeta de las credenciales del bot"))?;
    let target_meta = metadata(target)?;
    // Sin copia divergente, no se escribe ni se toma el cerrojo. Esto
    // conserva el arranque desde una carpeta personal de solo lectura.
    if use_env && target_meta.as_ref().is_none_or(|m| !m.is_symlink()) {
        return Ok(());
    }
    if !use_env
        && target_meta.as_ref().is_some_and(fs::Metadata::is_symlink)
        && fs::read_link(target).is_ok_and(|link| link == source)
    {
        return Ok(());
    }
    if !use_env && target_meta.is_none() && metadata(source)?.is_none() {
        return Ok(());
    }
    if !parent.is_dir() {
        // Sin configuración en disco puede haber autenticación por otros medios. Un
        // fichero local no se promociona si ya no existe la carpeta de la persona.
        if target_meta.as_ref().is_none_or(|m| m.is_symlink()) || use_env {
            return Ok(());
        }
        return Err(invalid("falta la carpeta de las credenciales personales"));
    }
    if parent.canonicalize()? == target_parent.canonicalize()? {
        return Ok(());
    }

    // Codex exec y app-server comparten tanto auth.json como este cerrojo. El
    // fichero de bloqueo nunca se sustituye, a diferencia de las credenciales.
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(parent.join(".omabot-credentials.lock"))?;
    if !lock.metadata()?.is_file() {
        return Err(invalid(
            "el bloqueo de credenciales no es un fichero ordinario",
        ));
    }
    lock.lock()?;

    let target_meta = metadata(target)?;
    if let Some(meta) = &target_meta
        && meta.is_symlink()
    {
        if fs::read_link(target)? != source {
            return Err(invalid(
                "el enlace de credenciales no apunta a la carpeta personal",
            ));
        }
        if use_env {
            fs::remove_file(target)?;
        }
        return Ok(());
    }
    if use_env {
        return Ok(());
    }

    let source_meta = metadata(source)?;
    if target_meta.is_none() && source_meta.is_none() {
        return Ok(());
    }
    if source_meta.as_ref().is_some_and(|m| !m.is_file()) {
        return Err(invalid(
            "las credenciales personales no son un fichero ordinario",
        ));
    }
    if let Some(meta) = target_meta {
        if !meta.is_file() {
            return Err(invalid(
                "las credenciales del bot no son un fichero ordinario",
            ));
        }
        let local = read(target)?;
        let personal = source_meta.is_some().then(|| read(source)).transpose()?;
        let local_freshness = freshness(engine, &local);
        let personal_freshness = personal.as_deref().and_then(|b| freshness(engine, b));
        if local_freshness.is_none() && personal_freshness.is_none() {
            return Err(invalid(
                "no hay credenciales válidas del bot ni de la persona; vuelve a iniciar sesión",
            ));
        }
        // Sin sesión personal válida (la persona cerró sesión o el fichero no se entiende),
        // no se recrea la suya desde la del bot: se deja la copia del bot como está.
        if personal_freshness.is_none() {
            return Ok(());
        }
        // Solo una sesión OAuth comparable se promueve. Una credencial personal
        // de otro tipo se conserva, y ante empate gana siempre la persona.
        if let Some(Freshness::OAuth(local_date)) = local_freshness
            && let Some(Freshness::OAuth(personal_date)) = personal_freshness
            && local_date > personal_date
        {
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            tmp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))?;
            tmp.write_all(&local)?;
            tmp.as_file().sync_all()?;
            // La CLI de la persona no conoce nuestro bloqueo. No sobrescribir
            // un cambio externo que ya se pueda observar antes del rename.
            let current = metadata(source)?.map(|_| read(source)).transpose()?;
            if personal != current {
                return Err(invalid(
                    "las credenciales personales cambiaron durante la reconciliación",
                ));
            }
            tmp.persist(source).map_err(|e| e.error)?;
        }
    }
    // El enlace nuevo vive en el mismo sistema de ficheros. Nunca se borra
    // primero el fichero del bot: si falla el rename, se conserva su copia.
    let staging = tempfile::tempdir_in(target_parent)?;
    let link = staging.path().join("credenciales");
    symlink(source, &link)?;
    fs::rename(link, target)
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum Freshness {
    OAuth(jiff::Timestamp),
    Other,
}

#[cfg(unix)]
fn freshness(engine: &str, bytes: &[u8]) -> Option<Freshness> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let has_token =
        |value: &serde_json::Value| value.as_str().is_some_and(|s| !s.trim().is_empty());
    let date = if engine == ENGINE_CLAUDE {
        let oauth = &value["claudeAiOauth"];
        // Caducar el acceso no invalida el refresh token. La CLI decide si
        // todavía lo puede canjear; aquí solo comprobamos estructura y orden.
        if !has_token(&oauth["accessToken"]) || !has_token(&oauth["refreshToken"]) {
            return None;
        }
        let expires_at = oauth["expiresAt"].as_i64().filter(|ms| *ms > 0)?;
        jiff::Timestamp::from_millisecond(expires_at).ok()?
    } else {
        if has_token(&value["OPENAI_API_KEY"])
            || has_token(&value["personal_access_token"])
            || has_token(&value["agent_identity"])
            || (has_token(&value["agent_identity"]["agent_runtime_id"])
                && has_token(&value["agent_identity"]["agent_private_key"]))
            || value["bedrock_api_key"].is_object()
            || value["bedrock_access_keys"].is_object()
        {
            return Some(Freshness::Other);
        }
        let tokens = &value["tokens"];
        if !has_token(&tokens["access_token"]) || !has_token(&tokens["refresh_token"]) {
            return None;
        }
        value["last_refresh"].as_str()?.parse().ok()?
    };
    Some(Freshness::OAuth(date))
}

#[cfg(not(unix))]
fn reconcile_file(_engine: &str, source: &Path, target: &Path, use_env: bool) -> io::Result<()> {
    if !use_env && !target.exists() && source.is_file() {
        let mut tmp = tempfile::NamedTempFile::new_in(target.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "falta la carpeta de las credenciales del bot",
            )
        })?)?;
        io::copy(&mut std::fs::File::open(source)?, tmp.as_file_mut())?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(target).map_err(|e| e.error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare_isolated(
        root: &Path,
        engine: &str,
        personal: Option<&Path>,
    ) -> io::Result<Option<PathBuf>> {
        let dir = prepare_directory(root, engine)?;
        if let Some(dir) = &dir {
            reconcile(dir, engine, personal, false)?;
        }
        Ok(dir)
    }

    #[test]
    fn only_cli_engines_with_a_config_dir_isolate() {
        assert_eq!(home_var(ENGINE_CLAUDE), Some("CLAUDE_CONFIG_DIR"));
        assert_eq!(home_var(ENGINE_CODEX), Some("CODEX_HOME"));
        assert_eq!(home_var(ENGINE_CODEX_APP), Some("CODEX_HOME"));
        for e in [
            "grok",
            "ollama",
            "openai-compat",
            "acp",
            "hermes",
            "opencode",
            "fake",
        ] {
            assert!(!supports_isolation(e), "{e}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn isolated_home_links_only_the_credentials() {
        let tmp = tempfile::tempdir().unwrap();
        let personal = tmp.path().join("persona");
        std::fs::create_dir_all(&personal).unwrap();
        std::fs::write(personal.join(".credentials.json"), "{}").unwrap();
        std::fs::write(personal.join("CLAUDE.md"), "mis reglas personales").unwrap();
        std::fs::write(personal.join("settings.json"), "{\"hooks\":{}}").unwrap();
        let root = tmp.path().join("bot");
        let dir = prepare_isolated(&root, ENGINE_CLAUDE, Some(&personal))
            .unwrap()
            .unwrap();
        assert_eq!(dir, root.join("claude"));
        let link = dir.join(".credentials.json");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            personal.join(".credentials.json")
        );
        // Nada más de la persona: ni su CLAUDE.md ni sus ajustes.
        assert!(!dir.join("CLAUDE.md").exists());
        assert!(!dir.join("settings.json").exists());
        // Otra vez: no falla ni cambia nada.
        prepare_isolated(&root, ENGINE_CLAUDE, Some(&personal)).unwrap();
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    }

    #[cfg(unix)]
    fn oauth(engine: &str, newer: bool) -> Vec<u8> {
        let marker = if newer { "reciente" } else { "anterior" };
        let value = if engine == ENGINE_CLAUDE {
            serde_json::json!({"claudeAiOauth": {
                "accessToken": marker,
                "refreshToken": format!("renovación-{marker}"),
                "expiresAt": if newer { 22_000 } else { 21_000 },
            }})
        } else {
            serde_json::json!({
                "tokens": {"access_token": marker, "refresh_token": format!("renovación-{marker}")},
                "last_refresh": if newer { "2026-03-02T08:45:00Z" } else { "2026-03-02T09:30:00+01:00" },
            })
        };
        // En Codex, la segunda fecha es posterior al convertir ambos husos a UTC.
        serde_json::to_vec(&value).unwrap()
    }

    #[cfg(unix)]
    fn reconcile_rotations(engine: &str) {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir().unwrap();
        let personal = tmp.path().join("persona");
        std::fs::create_dir(&personal).unwrap();
        let name = credential_files(engine)[0];
        let source = personal.join(name);
        let old = oauth(engine, false);
        let new = oauth(engine, true);
        let dir = prepare_directory(&tmp.path().join("bot"), engine)
            .unwrap()
            .unwrap();
        let target = dir.join(name);
        std::fs::write(&source, &new).unwrap();
        let original = source.metadata().unwrap().ino();

        for local in [old.as_slice(), new.as_slice(), b"incompleto".as_slice()] {
            if target.is_symlink() {
                std::fs::remove_file(&target).unwrap();
            }
            std::fs::write(&target, local).unwrap();
            reconcile(&dir, engine, Some(&personal), false).unwrap();
            assert_eq!(std::fs::read_link(&target).unwrap(), source);
            assert_eq!(source.metadata().unwrap().ino(), original);
        }

        // La CLI sustituye el enlace mediante rename al renovar.
        std::fs::write(&source, &old).unwrap();
        let replacement = dir.join("renovacion");
        std::fs::write(&replacement, &new).unwrap();
        std::fs::rename(replacement, &target).unwrap();
        reconcile(&dir, engine, Some(&personal), false).unwrap();
        assert_eq!(std::fs::read_link(&target).unwrap(), source);
        let updated = source.metadata().unwrap();
        assert_eq!(updated.permissions().mode() & 0o777, 0o600);
        assert_ne!(updated.ino(), original);
        assert!(std::fs::read(&source).unwrap() == new);
    }

    /// Si la persona cerró sesión (sin fichero o sin sesión válida), el bot no recrea la suya:
    /// su carpeta no se toca y el bot conserva su copia.
    #[cfg(unix)]
    #[test]
    fn a_logged_out_person_is_not_logged_back_in_by_a_bot() {
        for engine in [ENGINE_CLAUDE, ENGINE_CODEX] {
            let tmp = tempfile::tempdir().unwrap();
            let personal = tmp.path().join("persona");
            std::fs::create_dir(&personal).unwrap();
            let name = credential_files(engine)[0];
            let source = personal.join(name);
            let dir = prepare_directory(&tmp.path().join("bot"), engine)
                .unwrap()
                .unwrap();
            let target = dir.join(name);
            let local = oauth(engine, true);
            for personal_state in [None, Some(b"{}".as_slice())] {
                let _ = std::fs::remove_file(&source);
                if let Some(bytes) = personal_state {
                    std::fs::write(&source, bytes).unwrap();
                }
                if target.is_symlink() {
                    std::fs::remove_file(&target).unwrap();
                }
                std::fs::write(&target, &local).unwrap();
                reconcile(&dir, engine, Some(&personal), false).unwrap();
                assert!(!target.is_symlink(), "{engine}");
                assert_eq!(std::fs::read(&target).unwrap(), local);
                match personal_state {
                    None => assert!(!source.exists(), "{engine}"),
                    Some(bytes) => assert_eq!(std::fs::read(&source).unwrap(), bytes),
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn claude_reconciles_detached_oauth_by_expiry() {
        reconcile_rotations(ENGINE_CLAUDE);
    }

    #[cfg(unix)]
    #[test]
    fn codex_reconciles_detached_oauth_by_last_refresh_in_utc() {
        reconcile_rotations(ENGINE_CODEX);
        reconcile_rotations(ENGINE_CODEX_APP);
    }

    #[cfg(unix)]
    #[test]
    fn invalid_copies_stay_untouched_and_report_a_safe_error() {
        let tmp = tempfile::tempdir().unwrap();
        let personal = tmp.path().join("persona");
        std::fs::create_dir(&personal).unwrap();
        let source = personal.join(".credentials.json");
        let dir = prepare_directory(tmp.path(), ENGINE_CLAUDE)
            .unwrap()
            .unwrap();
        let target = dir.join(".credentials.json");
        let invalid = br#"{"claudeAiOauth":{"expiresAt":60000,"accessToken":"solo-ejemplo"}}"#;
        std::fs::write(&source, invalid).unwrap();
        std::fs::write(&target, b"fichero-roto").unwrap();
        let error = reconcile(&dir, ENGINE_CLAUDE, Some(&personal), false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("no hay credenciales válidas"));
        assert!(!error.to_string().contains("solo-ejemplo"));
        assert!(std::fs::read(&source).unwrap() == invalid);
        assert!(std::fs::read(&target).unwrap() == b"fichero-roto");
        assert!(!target.is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn codex_leaves_a_personal_api_key_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = prepare_directory(tmp.path(), ENGINE_CODEX)
            .unwrap()
            .unwrap();
        let src = tmp.path().join("auth.json");
        let key = br#"{"OPENAI_API_KEY":"clave-inventada"}"#;
        std::fs::write(&src, key).unwrap();
        std::fs::write(dir.join("auth.json"), oauth(ENGINE_CODEX, true)).unwrap();
        reconcile(&dir, ENGINE_CODEX, Some(tmp.path()), false).unwrap();
        assert!(std::fs::read(src).unwrap() == key);
        assert!(dir.join("auth.json").is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_reconciliations_keep_the_newest_rotation() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join(".credentials.json");
        std::fs::write(&source, oauth(ENGINE_CLAUDE, false)).unwrap();
        let older = prepare_directory(&tmp.path().join("a"), ENGINE_CLAUDE)
            .unwrap()
            .unwrap();
        let newer = prepare_directory(&tmp.path().join("b"), ENGINE_CLAUDE)
            .unwrap()
            .unwrap();
        std::fs::write(older.join(".credentials.json"), oauth(ENGINE_CLAUDE, false)).unwrap();
        std::fs::write(newer.join(".credentials.json"), oauth(ENGINE_CLAUDE, true)).unwrap();
        let ready = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for dir in [&older, &newer] {
                let ready = &ready;
                let personal = tmp.path();
                scope.spawn(move || {
                    ready.wait();
                    reconcile(dir, ENGINE_CLAUDE, Some(personal), false).unwrap();
                });
            }
        });
        assert!(std::fs::read(source).unwrap() == oauth(ENGINE_CLAUDE, true));
        assert!(older.join(".credentials.json").is_symlink());
        assert!(newer.join(".credentials.json").is_symlink());
    }

    #[test]
    fn codex_links_auth_and_unknown_engines_do_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let personal = tmp.path().join("codex-persona");
        std::fs::create_dir_all(&personal).unwrap();
        std::fs::write(personal.join("auth.json"), "{}").unwrap();
        std::fs::write(personal.join("config.toml"), "model = \"x\"").unwrap();
        let root = tmp.path().join("bot");
        let dir = prepare_isolated(&root, ENGINE_CODEX_APP, Some(&personal))
            .unwrap()
            .unwrap();
        assert_eq!(dir, root.join("codex"));
        assert!(dir.join("auth.json").exists());
        assert!(!dir.join("config.toml").exists());
        assert_eq!(
            prepare_isolated(&root, "grok", Some(&personal)).unwrap(),
            None
        );
        // Sin credenciales de la persona (p. ej. con clave de API), la carpeta queda vacía.
        let empty = prepare_isolated(&tmp.path().join("otro"), ENGINE_CLAUDE, None)
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read_dir(empty).unwrap().count(), 0);
    }
}
