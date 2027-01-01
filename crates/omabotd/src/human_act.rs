//! Acto humano fuera del socket: la contraseña del equipo, pedida por polkit (ADR 0007 y 0010).
//!
//! Se usa `pkcheck`, que trae polkit, sin detalles ni texto propio: un daemon de usuario no es de
//! confianza para personalizar el diálogo. El texto fijo está en la política, que es de root.

use std::{path::PathBuf, process::Stdio, time::Duration};

use tokio::{io::AsyncReadExt, process::Command};

/// Acción de `packaging/polkit/es.omabot.policy`.
pub(crate) const AUTONOMY_ACTION: &str = "es.omabot.autonomy";
const PKCHECK: &str = "/usr/bin/pkcheck";
/// Consulta sin diálogo.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Lo que se deja a la persona para escribir la contraseña.
const DIALOG_TIMEOUT: Duration = Duration::from_secs(120);
/// Tope de la salida de error que se lee.
const MAX_ERROR: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Falta polkit o la política de omaBOT.
    NotInstalled,
    /// El sistema lo daría por bueno sin preguntar: no probaría que hay una persona.
    WouldNotAsk,
    /// El sistema no lo permite desde esta sesión.
    NotAllowed,
    /// Nadie puede enseñar el diálogo, o la contraseña no vale.
    NotConfirmed,
    Dismissed,
    Expired,
}

impl Refusal {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::NotInstalled => {
                "Falta en este equipo la pieza que pide tu contraseña. Viene con el paquete de omaBOT."
            }
            Self::WouldNotAsk => {
                "Este equipo no pediría tu contraseña, así que no se puede comprobar que eres tú."
            }
            Self::NotAllowed => "El sistema no deja confirmarlo desde esta sesión.",
            Self::NotConfirmed => "No se ha podido confirmar con tu contraseña.",
            Self::Dismissed => "Has cerrado la petición de contraseña.",
            Self::Expired => "Se ha acabado el tiempo para escribir la contraseña.",
        }
    }
}

/// El proceso que pide, identificado por el daemon al aceptar su conexión.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Subject {
    pub(crate) pid: i32,
    pub(crate) start_ticks: u64,
    pub(crate) uid: u32,
}

pub(crate) struct Polkit {
    program: PathBuf,
    dialog: Duration,
}

enum Verdict {
    Yes,
    No,
    NeedsPerson,
    Dismissed,
}

impl Polkit {
    pub(crate) fn system() -> Self {
        Self {
            program: PKCHECK.into(),
            dialog: DIALOG_TIMEOUT,
        }
    }

    #[cfg(test)]
    pub(crate) fn fake(program: PathBuf, dialog: Duration) -> Self {
        Self { program, dialog }
    }

    /// Pide la contraseña. Antes comprueba que el sistema la pedirá de verdad: una regla que lo
    /// autorice sin preguntar, o una autorización guardada, no prueban que haya una persona.
    pub(crate) async fn confirm(&self, action: &str, subject: Subject) -> Result<(), Refusal> {
        match self.check(action, subject, false).await? {
            Verdict::NeedsPerson => {}
            Verdict::Yes => return Err(Refusal::WouldNotAsk),
            Verdict::No | Verdict::Dismissed => return Err(Refusal::NotAllowed),
        }
        match self.check(action, subject, true).await? {
            Verdict::Yes => Ok(()),
            Verdict::Dismissed => Err(Refusal::Dismissed),
            Verdict::No | Verdict::NeedsPerson => Err(Refusal::NotConfirmed),
        }
    }

    async fn check(&self, action: &str, subject: Subject, ask: bool) -> Result<Verdict, Refusal> {
        let Subject {
            pid,
            start_ticks,
            uid,
        } = subject;
        let mut command = Command::new(&self.program);
        command
            .args(["--action-id", action, "--process"])
            .arg(format!("{pid},{start_ticks},{uid}"))
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if ask {
            command.arg("--allow-user-interaction");
        }
        let mut child = command.spawn().map_err(|e| {
            tracing::warn!("no se pudo preguntar a polkit: {e}");
            Refusal::NotInstalled
        })?;
        let stderr = child.stderr.take();
        let run = async {
            let mut said = Vec::new();
            if let Some(mut stderr) = stderr {
                let _ = (&mut stderr).take(MAX_ERROR).read_to_end(&mut said).await;
                // Lo que pase del tope se descarta, sin dejar el proceso atascado.
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            }
            (child.wait().await, said)
        };
        let limit = if ask { self.dialog } else { PROBE_TIMEOUT };
        let (status, said) = tokio::time::timeout(limit, run)
            .await
            .map_err(|_| Refusal::Expired)?;
        // Los códigos son los de pkcheck(1).
        match status.ok().and_then(|s| s.code()) {
            Some(0) => Ok(Verdict::Yes),
            Some(1) => Ok(Verdict::No),
            Some(2) => Ok(Verdict::NeedsPerson),
            Some(3) => Ok(Verdict::Dismissed),
            code => {
                let said = String::from_utf8_lossy(&said);
                tracing::warn!(?code, "polkit no ha podido contestar: {}", said.trim());
                Err(if said.contains("is not registered") {
                    Refusal::NotInstalled
                } else {
                    Refusal::NotConfirmed
                })
            }
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod fixture {
    use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};

    use super::Polkit;

    /// Un `pkcheck` que anota cada llamada en `calls` y sale con `probe` sin diálogo o con
    /// `dialog` si se le deja preguntar. `extra` corre antes de salir del diálogo.
    pub(crate) fn polkit(dir: &Path, probe: i32, dialog: i32, extra: &str) -> Polkit {
        let program = dir.join("pkcheck");
        let calls = dir.join("calls");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in\n*--allow-user-interaction*)\n{extra}\nexit {dialog};;\nesac\n\
                 [ {probe} = 127 ] && echo 'Error: Action x is not registered' >&2\nexit {probe}\n",
                calls.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Polkit::fake(program, Duration::from_secs(5))
    }

    pub(crate) fn calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const APP: Subject = Subject {
        pid: 41,
        start_ticks: 123,
        uid: 1000,
    };

    async fn ask(probe: i32, dialog: i32) -> (Result<(), Refusal>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let polkit = fixture::polkit(dir.path(), probe, dialog, "");
        let answer = polkit.confirm(AUTONOMY_ACTION, APP).await;
        (answer, fixture::calls(dir.path()))
    }

    #[tokio::test]
    async fn only_a_password_typed_now_counts() {
        let (answer, calls) = ask(2, 0).await;
        assert_eq!(answer, Ok(()));
        assert_eq!(
            calls,
            [
                "--action-id es.omabot.autonomy --process 41,123,1000",
                "--action-id es.omabot.autonomy --process 41,123,1000 --allow-user-interaction",
            ]
        );
        for (probe, dialog, reason, asked) in [
            (0, 0, Refusal::WouldNotAsk, 1),
            (1, 0, Refusal::NotAllowed, 1),
            (127, 0, Refusal::NotInstalled, 1),
            (126, 0, Refusal::NotConfirmed, 1),
            (2, 1, Refusal::NotConfirmed, 2),
            (2, 2, Refusal::NotConfirmed, 2),
            (2, 3, Refusal::Dismissed, 2),
        ] {
            let (answer, calls) = ask(probe, dialog).await;
            assert_eq!(answer, Err(reason), "{probe} {dialog}");
            assert_eq!(calls.len(), asked, "{probe} {dialog}");
        }
    }

    #[tokio::test]
    async fn a_missing_or_silent_system_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let missing = Polkit::fake(dir.path().join("no-existe"), Duration::from_secs(5));
        assert_eq!(
            missing.confirm(AUTONOMY_ACTION, APP).await,
            Err(Refusal::NotInstalled)
        );
        let mut slow = fixture::polkit(dir.path(), 2, 0, "exec sleep 30");
        slow.dialog = Duration::from_millis(200);
        assert_eq!(
            slow.confirm(AUTONOMY_ACTION, APP).await,
            Err(Refusal::Expired)
        );
    }

    #[test]
    fn the_installed_policy_always_asks_the_person_at_the_desk() {
        let policy = include_str!("../../../packaging/polkit/es.omabot.policy");
        assert!(policy.contains(&format!("<action id=\"{AUTONOMY_ACTION}\">")));
        assert_eq!(policy.matches("<action ").count(), 1);
        for rule in [
            "<allow_any>no</allow_any>",
            "<allow_inactive>no</allow_inactive>",
            "<allow_active>auth_self</allow_active>",
        ] {
            assert!(policy.contains(rule), "{rule}");
        }
    }
}
