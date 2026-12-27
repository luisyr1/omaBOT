//! Guarda un login por dominio exacto y lo entrega solo a un destino fijado por la persona.
use std::{
    path::Path,
    process::Stdio,
    sync::Arc,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use omabot_proto::{
    Approval, Bot, BotId, MAX_SECRET_VALUE_BYTES, Reply, SecretString, Urgency,
    vault::{VaultCommand, VaultEntry},
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

use super::{AskOptions, AskOutcome, Failure, Hub, bad, not_found};

const KEY: &str = "credential_vault";
pub(super) const ACTION: &str = "vault_login";
const PERMIT: &str = "Permitir";
const DENY: &str = "Denegar";
const LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, Deserialize, Serialize)]
struct Entry {
    public: VaultEntry,
    reference: String,
}

#[derive(Deserialize, Serialize)]
struct Login {
    username: SecretString,
    password: SecretString,
}

pub(crate) fn site_key(site: &str) -> Result<String, Failure> {
    let site = site.trim().to_ascii_lowercase();
    if site.len() > 253
        || !site.contains('.')
        || !site.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(bad(
            "usa un dominio exacto, sin esquema, puerto, ruta ni comodines",
        ));
    }
    Ok(site)
}

fn clean(text: &str) -> bool {
    !text.chars().any(char::is_control) && crate::injection::approval_text(text).1.is_none()
}

async fn validate_command(mut command: VaultCommand) -> Result<VaultCommand, Failure> {
    if !Path::new(&command.program).is_absolute()
        || !clean(&command.program)
        || command.args.len() > 32
        || command.args.iter().any(|a| !clean(a))
    {
        return Err(bad(
            "usa una ruta absoluta y argumentos literales sin caracteres ocultos",
        ));
    }
    let path = tokio::fs::canonicalize(&command.program)
        .await
        .map_err(|_| bad("no se pudo resolver el programa de la bóveda"))?;
    if !path.is_file() {
        return Err(bad("el destino de la bóveda no es un fichero"));
    }
    command.program = path
        .into_os_string()
        .into_string()
        .map_err(|_| bad("la ruta del programa no es texto UTF-8"))?;
    if !clean(&command.program) || command_text(&command).len() > 1600 {
        return Err(bad(
            "el programa y sus argumentos son demasiado largos o contienen caracteres ocultos",
        ));
    }
    Ok(command)
}

fn command_text(command: &VaultCommand) -> String {
    // Muestra los límites exactos incluso con espacios o comillas. No es una línea de shell.
    serde_json::json!([&command.program, &command.args]).to_string()
}

impl Hub {
    fn vault_read(&self) -> Result<Vec<Entry>, Failure> {
        let json = self.dbx(|s| s.get_setting(KEY))?;
        json.map_or_else(
            || Ok(Vec::new()),
            |s| {
                serde_json::from_str(&s)
                    .map_err(|_| bad("los metadatos de la bóveda no se pueden leer"))
            },
        )
    }

    fn vault_write(&self, entries: &[Entry]) -> Result<(), Failure> {
        let json =
            serde_json::to_string(entries).map_err(|_| bad("no se pudo preparar la bóveda"))?;
        self.dbx(|s| s.put_setting(KEY, &json))
    }

    fn vault_reply(entries: Vec<Entry>) -> Reply {
        Reply::VaultEntries {
            entries: entries.into_iter().map(|e| e.public).collect(),
        }
    }

    pub(super) async fn vault_list(&self) -> Result<Reply, Failure> {
        let _lock = self.vault_lock.lock().await;
        Ok(Self::vault_reply(self.vault_read()?))
    }

    pub(super) async fn vault_save(
        &self,
        site: &str,
        command: VaultCommand,
        username: SecretString,
        password: SecretString,
    ) -> Result<Reply, Failure> {
        let site = site_key(site)?;
        let command = validate_command(command).await?;
        if username.expose().trim().is_empty()
            || username.expose().contains('\0')
            || username.expose().len() > MAX_SECRET_VALUE_BYTES
        {
            return Err(bad(
                "el usuario no puede estar vacío, superar el límite ni contener el carácter nulo",
            ));
        }
        if let Some(why) = super::botsecrets::value_error(password.expose()) {
            return Err(bad(why));
        }
        if std::iter::once(&site)
            .chain(std::iter::once(&command.program))
            .chain(&command.args)
            .any(|s| s.contains(password.expose()))
        {
            return Err(bad("la contraseña solo puede ir en su campo enmascarado"));
        }
        let _lock = self.vault_lock.lock().await;
        let mut entries = self.vault_read()?;
        let old = entries.iter().find(|e| e.public.site == site).cloned();
        if old.is_none() && entries.len() >= 128 {
            return Err(bad("la bóveda admite hasta 128 sitios"));
        }
        self.timeline.remember_vault_secret(username.expose());
        self.timeline.remember_vault_secret(password.expose());
        let reference = crate::secrets::new_reference();
        let login = serde_json::to_string(&Login { username, password })
            .map_err(|_| bad("no se pudo preparar el login"))?;
        let label = format!("omaBOT · bóveda · {site}");
        let key = reference.clone();
        self.with_secrets(move |s| s.set(&key, &label, &login))
            .await?;
        entries.retain(|e| e.public.site != site);
        entries.push(Entry {
            public: VaultEntry {
                site,
                command,
                grants: Vec::new(),
            },
            reference: reference.clone(),
        });
        entries.sort_by(|a, b| a.public.site.cmp(&b.public.site));
        if let Err(failure) = self.vault_write(&entries) {
            let _ = self.with_secrets(move |s| s.delete(&reference)).await;
            return Err(failure);
        }
        if let Some(old) = old {
            self.with_secrets(move |s| s.delete(&old.reference)).await?;
        }
        Ok(Self::vault_reply(entries))
    }

    pub(super) async fn vault_remove(&self, site: &str) -> Result<Reply, Failure> {
        let site = site_key(site)?;
        let _lock = self.vault_lock.lock().await;
        let mut entries = self.vault_read()?;
        let index = entries
            .iter()
            .position(|e| e.public.site == site)
            .ok_or_else(|| not_found("ese sitio no está en la bóveda"))?;
        let removed = entries.remove(index);
        self.with_secrets(move |s| s.delete(&removed.reference))
            .await?;
        self.vault_write(&entries)?;
        Ok(Self::vault_reply(entries))
    }

    pub(super) async fn vault_grant(
        &self,
        site: &str,
        bot: BotId,
        allow: bool,
    ) -> Result<Reply, Failure> {
        let site = site_key(site)?;
        let _lock = self.vault_lock.lock().await;
        if allow && self.dbx(|s| s.get_bot(bot))?.is_none() {
            return Err(not_found("ese bot no existe"));
        }
        let mut entries = self.vault_read()?;
        let entry = entries
            .iter_mut()
            .find(|e| e.public.site == site)
            .ok_or_else(|| not_found("ese sitio no está en la bóveda"))?;
        entry.public.grants.retain(|id| *id != bot);
        if allow {
            entry.public.grants.push(bot);
        }
        self.vault_write(&entries)?;
        Ok(Self::vault_reply(entries))
    }

    /// Segunda barrera: un valor que aparezca en texto del motor se tapa con el filtro
    /// general y deja una alerta sin datos de la credencial.
    pub(super) fn audit_vault_engine_output(&self, bot: BotId, text: &str, audited: &mut bool) {
        if !*audited && self.timeline.detects_vault_secret(text) {
            *audited = true;
            let notice = "Posible fuga de la bóveda en la salida del motor: valor redactado.";
            tracing::warn!(%bot, "{notice}");
            self.record_omabot_tool(
                bot,
                "vault_leak",
                &serde_json::Value::Null,
                notice,
                true,
                Duration::ZERO,
            );
        }
    }

    /// ¿Vale para el turno en curso de `bot` la concesión persistente de un sitio? Solo si la
    /// tabla de [`super::outflow`] deja usar un permiso ya concedido con lo que ha leído.
    pub(super) fn vault_granted(&self, bot: BotId, grants: &[BotId]) -> bool {
        grants.contains(&bot)
            && self.turn_info(bot).verdict(&super::outflow::Act::Vault)
                == super::outflow::Verdict::Continue
    }

    pub(crate) async fn vault_login(
        self: &Arc<Self>,
        bot: &Bot,
        site: &str,
    ) -> Result<String, Failure> {
        let (_, task) = self.turn_of(bot.id);
        let receipt = super::receipts::ReceiptDraft::new("boveda", "iniciada")
            .operation("usar_login")
            .bot(bot.id)
            .task(task)
            .reference(Some(uuid::Uuid::now_v7()));
        self.receipt_action(receipt, self.run_vault_login(bot, site))
            .await
    }

    async fn run_vault_login(self: &Arc<Self>, bot: &Bot, site: &str) -> Result<String, Failure> {
        let site = site_key(site)?;
        let lookup = || {
            self.vault_read()?
                .into_iter()
                .find(|e| e.public.site == site)
                .ok_or_else(|| not_found("ese sitio no está en la bóveda"))
        };
        let entry = {
            let _lock = self.vault_lock.lock().await;
            lookup()?
        };
        // Un turno (o una sesión en la terminal) que ha leído contenido externo, él o quien le
        // hizo el encargo, no hereda la concesión persistente.
        let granted = self.vault_granted(bot.id, &entry.public.grants);
        if !granted {
            let wait = Duration::from_secs(120);
            let question = format!(
                "{} quiere usar «secreto:{site}» en el programa configurado {}. ¿Lo permites solo esta vez?",
                bot.name,
                command_text(&entry.public.command)
            );
            let (_, answer) = self
                .ask_human(
                    bot,
                    question,
                    vec![PERMIT.into(), DENY.into()],
                    Urgency::Normal,
                    wait,
                    AskOptions {
                        expires_in: Some(wait),
                        approval: Some(Approval {
                            action: ACTION.into(),
                            scope: site.clone(),
                        }),
                        no_grant: true,
                        ..Default::default()
                    },
                )
                .await?;
            if !matches!(answer, AskOutcome::Answered(answer) if answer == PERMIT) {
                return Err(bad("no se autorizó el uso del login"));
            }
        }

        // La aprobación no vale si la entrada cambió mientras la persona decidía.
        // Conserva el cerrojo hasta arrancar el hijo, pero no durante su ejecución.
        let (mut process, login, mut group) = {
            let _lock = self.vault_lock.lock().await;
            let current = lookup()?;
            if current.reference != entry.reference
                || (granted && !self.vault_granted(bot.id, &current.public.grants))
            {
                return Err(bad(
                    "cambió la entrada o su autorización; solicita el login de nuevo",
                ));
            }
            let key = current.reference;
            let encoded = self
                .with_secrets(move |s| s.get(&key))
                .await?
                .ok_or_else(|| not_found("el login no está en el llavero"))?;
            let login: Login = serde_json::from_str(&encoded)
                .map_err(|_| bad("el login del llavero no se puede leer"))?;
            self.timeline.remember_vault_secret(login.username.expose());
            self.timeline.remember_vault_secret(login.password.expose());
            let command = current.public.command;
            let mut child = Command::new(command.program);
            child
                .args(command.args)
                .env_clear()
                .current_dir("/")
                .env("OMABOT_VAULT_USERNAME", login.username.expose())
                .env("OMABOT_VAULT_PASSWORD", login.password.expose());
            let (mut child, execution) = omabot_engines::Execution::prepare(
                child,
                cfg!(target_os = "linux").then_some("boveda"),
                true,
            )
            .await;
            child
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let (process, group) = execution
                .spawn(child)
                .map_err(|_| bad("no se pudo arrancar el programa de la bóveda"))?;
            self.receipt(
                super::receipts::ReceiptDraft::new("boveda", "credencial_entregada")
                    .operation("usar_login")
                    .bot(bot.id)
                    .task(self.turn_of(bot.id).1),
            );
            tracing::info!(bot = %bot.id, %site, granted, "uso de login de la bóveda autorizado");
            (process, login, group)
        };
        let stdout = process
            .stdout
            .take()
            .ok_or_else(|| bad("falta la salida de la bóveda"))?;
        let stderr = process
            .stderr
            .take()
            .ok_or_else(|| bad("falta la salida de error de la bóveda"))?;
        let leaked = AtomicBool::new(false);
        let scan = async {
            let (_, _, status) = tokio::try_join!(
                scan_pipe(stdout, &login, &leaked),
                scan_pipe(stderr, &login, &leaked),
                group.wait(&mut process)
            )?;
            Ok::<_, std::io::Error>(status)
        };
        // No se devuelve ni se registra ningún byte del comando, aunque el escaneo no vea
        // una coincidencia. El programa solo puede comunicar éxito o fallo por su estado.
        let result = tokio::time::timeout(LIMIT, scan).await;
        if leaked.load(Ordering::Relaxed) {
            tracing::warn!(bot = %bot.id, %site, "posible fuga de la bóveda: salida descartada");
            return Err(bad(
                "Posible fuga de la bóveda: la salida se descartó y el incidente quedó en la línea de tiempo.",
            ));
        }
        match result {
            Ok(Ok(status)) if status.success() => Ok(format!(
                "Se ejecutó el destino configurado para «secreto:{site}». La salida queda oculta."
            )),
            Ok(Ok(_)) => Err(bad(
                "falló el programa de la bóveda; la salida queda oculta",
            )),
            Ok(Err(_)) => Err(bad(
                "no se pudo leer el estado del programa; la salida queda oculta",
            )),
            Err(_) => Err(bad(
                "se agotó el plazo del programa; la salida queda oculta",
            )),
        }
    }
}

/// Inspecciona ambas tuberías sin almacenar la salida completa. El solape detecta un
/// valor partido entre lecturas (también si es corto o la salida no es UTF-8).
async fn scan_pipe(
    mut pipe: impl AsyncRead + Unpin,
    login: &Login,
    leaked: &AtomicBool,
) -> std::io::Result<()> {
    let values = [
        login.username.expose().as_bytes(),
        login.password.expose().as_bytes(),
    ];
    let overlap = values[0].len().max(values[1].len()).saturating_sub(1);
    let mut buffer = vec![0; overlap + 8192];
    let mut tail = 0;
    loop {
        let n = pipe.read(&mut buffer[tail..]).await?;
        if n == 0 {
            return Ok(());
        }
        let end = tail + n;
        if !leaked.load(Ordering::Relaxed) {
            if values
                .iter()
                .any(|v| !v.is_empty() && buffer[..end].windows(v.len()).any(|w| w == *v))
            {
                leaked.store(true, Ordering::Relaxed);
            }
            tail = end.min(overlap);
            buffer.copy_within(end - tail..end, 0);
        } else {
            tail = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_dns_references_have_no_wildcards_or_url_parts() {
        assert_eq!(site_key(" Sitio.INVALID ").unwrap(), "sitio.invalid");
        for bad in [
            "https://sitio.invalid",
            "sitio.invalid:443",
            "*.sitio.invalid",
            "sitio.invalid/otro",
            "a..invalid",
            concat!("personaje", "@", "sitio.invalid"),
            "sitio.invalid.",
        ] {
            assert!(site_key(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn literal_detection_across_reads_and_in_binary_output() {
        let password = concat!("simulacion-", "frontera");
        let login = Login {
            username: SecretString::new("ux"),
            password: SecretString::new(password),
        };
        let mut bytes = vec![0xff; 8192 + password.len() - 3];
        bytes.extend(password.as_bytes());
        let leaked = AtomicBool::new(false);
        scan_pipe(bytes.as_slice(), &login, &leaked).await.unwrap();
        assert!(leaked.load(Ordering::Relaxed));

        leaked.store(false, Ordering::Relaxed);
        scan_pipe(&b"un ux ficticio"[..], &login, &leaked)
            .await
            .unwrap();
        assert!(leaked.load(Ordering::Relaxed));

        leaked.store(false, Ordering::Relaxed);
        scan_pipe(&b"sin datos"[..], &login, &leaked).await.unwrap();
        assert!(!leaked.load(Ordering::Relaxed));
    }
}
