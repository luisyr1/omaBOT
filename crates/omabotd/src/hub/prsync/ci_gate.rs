//! En modo CI no hay un turno esperando: el sondeo reconcilia el estado remoto.

use omabot_forge::{
    CheckState, CiEvidence, CiStatus, DraftChange, Forge, ForgeKind, PullRequest, RepoRef,
    ResourceState,
};
use omabot_proto::{Task, now_ms};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;

use super::{Hub, SYNC_LOCK, forge_call};

const NO_CHECKS_MS: i64 = 15 * 60 * 1000;
/// Un repositorio sin CI nunca llega a «PR listo» (#1646): se dice por qué y qué hacer.
const NO_CHECKS_MERGE: &str = "la forja no muestra ninguna comprobación para esta versión y sin una \
     en verde omaBOT no ofrece fusionar. Si este repositorio no tiene CI, revisa el PR y fusiónalo \
     tú en la forja";
const RUNNING_MS: i64 = 90 * 60 * 1000;
const PR_CONVENTIONS: &str =
    "Convenciones de PR / Comprobar convenciones de bots (pull_request_target)";

fn green_summary(pr: &PullRequest) -> bool {
    !pr.head_sha.is_empty()
        && pr.ci_status == Some(CiStatus::Success)
        && pr
            .checks
            .is_some_and(|c| c.total > 0 && c.total == c.success)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CiPolicy {
    head: String,
    since: i64,
    #[serde(default)]
    external_head: bool,
    draft: bool,
    manual: bool,
    repairing: bool,
    accepted_at: Option<i64>,
    #[serde(default)]
    promotion: Option<Promotion>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Promotion {
    edited_at: i64,
    metadata: [u8; 32],
    green: BTreeMap<String, GreenCheck>,
    #[serde(default)]
    awaiting_edit: bool,
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct GreenCheck {
    at: i64,
    job: Option<(u64, u64)>,
    state: CheckState,
}

enum PromotionCi {
    Waiting,
    Green,
    Invalid,
}

type CiObservation = (Option<Vec<String>>, Vec<CiEvidence>);

fn pr_metadata(pr: &PullRequest) -> [u8; 32] {
    let mut hash = Sha256::new();
    for field in [
        pr.base.as_str(),
        &pr.title,
        pr.body.as_deref().unwrap_or(""),
    ] {
        hash.update(field.len().to_le_bytes());
        hash.update(field);
    }
    hash.finalize().into()
}

fn promotion_snapshot(
    pr: &PullRequest,
    evidence: &[CiEvidence],
) -> Option<BTreeMap<String, GreenCheck>> {
    let successes = evidence
        .iter()
        .filter(|c| c.state == CheckState::Success)
        .count();
    if usize::try_from(pr.checks?.success).ok()? != successes {
        return None;
    }
    let mut green = BTreeMap::new();
    for check in evidence {
        let snapshot = GreenCheck {
            at: stamp(check)?,
            job: check.gitea_job,
            state: check.state,
        };
        if !matches!(check.state, CheckState::Success | CheckState::Skipped)
            || green.insert(check.name.clone(), snapshot).is_some()
        {
            return None;
        }
    }
    let conventions = green.get(PR_CONVENTIONS)?;
    if conventions.state != CheckState::Success {
        return None;
    }
    Some(green)
}

impl Promotion {
    fn classify(
        &self,
        pr: &PullRequest,
        required: Option<&[String]>,
        evidence: &[CiEvidence],
    ) -> PromotionCi {
        let Some(counts) = pr.checks else {
            return PromotionCi::Invalid;
        };
        let total = self
            .green
            .values()
            .filter(|c| c.state == CheckState::Success)
            .count();
        if self.metadata != pr_metadata(pr)
            || usize::try_from(counts.total) != Ok(total)
            || evidence.len() != self.green.len()
            || required.is_some_and(|names| {
                names.iter().any(|name| {
                    self.green
                        .get(name)
                        .is_none_or(|c| c.state != CheckState::Success)
                })
            })
        {
            return PromotionCi::Invalid;
        }
        let now = now_ms();
        let mut seen = std::collections::BTreeSet::new();
        let mut changed = false;
        let mut pending = false;
        for check in evidence {
            let (Some(before), Some(at)) = (self.green.get(&check.name), stamp(check)) else {
                return PromotionCi::Invalid;
            };
            if !seen.insert(&check.name) {
                return PromotionCi::Invalid;
            }
            let actual = GreenCheck {
                at,
                job: check.gitea_job,
                state: check.state,
            };
            if check.name == PR_CONVENTIONS {
                if at < before.at {
                    return PromotionCi::Invalid;
                }
                pending = check.state == CheckState::Pending;
                if !pending && check.state != CheckState::Success {
                    return PromotionCi::Invalid;
                }
                let distinct_run = !matches!((before.job, actual.job),
                    (Some((previous, _)), Some((current, _))) if previous == current);
                // Un empate no acredita un verde posterior, incluso si cambia el ID.
                changed = at > before.at && distinct_run;
            } else if actual != *before {
                return PromotionCi::Invalid;
            }
        }
        let age = now.saturating_sub(self.edited_at);
        if pending {
            if age < RUNNING_MS
                && pr.ci_status == Some(CiStatus::Pending)
                && counts.pending == 1
                && counts.failure == 0
                && counts.success == counts.total - 1
            {
                return PromotionCi::Waiting;
            }
        } else if green_summary(pr) && counts.pending == 0 && counts.failure == 0 {
            if changed && age < RUNNING_MS {
                return PromotionCi::Green;
            }
            if !changed && age < NO_CHECKS_MS {
                // La edición ya está confirmada, pero Gitea aún muestra el verde anterior.
                return PromotionCi::Waiting;
            }
        }
        PromotionCi::Invalid
    }
}

fn policy_key(task: &Task, number: u64) -> String {
    format!("ci-draft-v2:{}:{number}", task.id)
}

const UNKNOWN_PROTECTION: &str = "la forja no informa de la protección de la rama base";

fn stamp(check: &CiEvidence) -> Option<i64> {
    check
        .started_at
        .as_ref()?
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_millisecond())
}

/// Un control omitido no cuenta ni a favor ni en contra, salvo que la rama base lo exija.
fn verified_checks<'a>(
    expected: &[String],
    evidence: &'a [CiEvidence],
) -> Option<Vec<&'a CiEvidence>> {
    let counted: Vec<_> = evidence
        .iter()
        .filter(|check| check.state != CheckState::Skipped)
        .collect();
    if counted.is_empty()
        || counted
            .iter()
            .any(|check| check.state != CheckState::Success)
    {
        return None;
    }
    // Decide la evidencia más reciente de cada control: si consta omitido, hace falta un
    // éxito del mismo nombre claramente posterior. Un empate o una fecha ausente no valen.
    let superseded = |skipped: &CiEvidence| {
        let mut same = counted.iter().filter(|c| c.name == skipped.name).peekable();
        same.peek().is_none()
            || stamp(skipped).is_some_and(|at| same.any(|c| stamp(c).is_some_and(|t| t > at)))
    };
    if evidence
        .iter()
        .any(|check| check.state == CheckState::Skipped && !superseded(check))
    {
        return None;
    }
    expected
        .iter()
        .all(|required| {
            let mut matches = evidence.iter().filter(|check| &check.name == required);
            matches
                .next()
                .is_some_and(|check| check.state == CheckState::Success)
                && matches.next().is_none()
        })
        .then_some(counted)
}

/// Si hay evidencia completa, indica si corresponde a una nueva ejecución.
fn verified_run(policy: &CiPolicy, expected: &[String], evidence: &[CiEvidence]) -> Option<bool> {
    let counted = verified_checks(expected, evidence)?;
    // Si hay un resultado posterior al verde anterior, no se puede mezclar
    // esa ejecución con los resultados antiguos de otros contextos del mismo SHA.
    // Un omitido también la delata, aunque luego no se le exija éxito.
    let rerun = policy
        .accepted_at
        .filter(|at| evidence.iter().any(|c| stamp(c).is_some_and(|t| t > *at)));
    let since = rerun.map_or(policy.since, |at| at.saturating_add(1));
    counted
        .iter()
        .all(|c| stamp(c).is_some_and(|t| t >= since))
        .then_some(rerun.is_some() || policy.accepted_at.is_none())
}

impl Hub {
    /// Comprobación de solo lectura para «PR listo» y el intento de fusión.
    pub(in crate::hub) async fn verify_merge_ci(
        &self,
        task: &Task,
        forge: &dyn Forge,
        repo: &RepoRef,
        pr: &PullRequest,
    ) -> Result<(), String> {
        if pr.ci_status == Some(CiStatus::NoChecks) {
            return Err(NO_CHECKS_MERGE.into());
        }
        if !green_summary(pr) {
            return Err(if pr.ci_status == Some(CiStatus::Success) {
                "el recuento del estado agregado falta o no acredita controles en verde".into()
            } else {
                "el estado agregado no está en verde".into()
            });
        }
        let policy = self.ci_policy(task, pr.number)?;
        if policy
            .as_ref()
            .is_some_and(|p| p.head != pr.head_sha || p.repairing || p.promotion.is_some())
        {
            return Err("queda pendiente verificar la CI y el borrador de esta cabecera".into());
        }
        let (expected, evidence) = tokio::join!(
            forge_call(
                "leer la protección de la rama base",
                forge.required_ci_checks(repo, &pr.base),
            ),
            forge_call(
                "leer los controles de la cabecera",
                forge.ci_evidence(repo, &pr.head_sha),
            ),
        );
        let expected = expected
            .map_err(|_| "no se pudo consultar la protección de la rama base".to_owned())?;
        let evidence = evidence
            .map_err(|_| "no se pudieron consultar los controles de la cabecera".to_owned())?;
        let Some(evidence) = evidence else {
            return Err(if expected.is_none() {
                format!("{UNKNOWN_PROTECTION} y falta evidencia completa de la CI")
            } else {
                "falta evidencia completa de la CI de la cabecera".into()
            });
        };
        if expected.is_none() && evidence.iter().any(|c| c.state == CheckState::Skipped) {
            return Err(format!(
                "{UNKNOWN_PROTECTION}: no se puede saber si exige los controles omitidos"
            ));
        }
        let required = expected.as_deref().unwrap_or(&[]);
        let verified = match policy {
            Some(policy) => verified_run(&policy, required, &evidence).is_some(),
            None => verified_checks(required, &evidence).is_some(),
        };
        if !verified {
            let detail =
                "la CI de la cabecera no acredita controles completos, vigentes y en verde";
            return Err(if expected.is_none() {
                format!("{UNKNOWN_PROTECTION} y {detail}")
            } else {
                detail.into()
            });
        }
        // El recuento de la forja ya excluye los omitidos.
        let successes = evidence
            .iter()
            .filter(|c| c.state == CheckState::Success)
            .count();
        if !pr
            .checks
            .is_some_and(|c| usize::try_from(c.success) == Ok(successes))
        {
            return Err(
                "el recuento del estado agregado no coincide con los controles de la cabecera"
                    .into(),
            );
        }
        Ok(())
    }

    pub(in crate::hub) fn is_ci_managed(&self, task: &Task, number: u64) -> bool {
        self.ci_policy(task, number)
            .is_ok_and(|policy| policy.is_some())
    }
    pub(super) fn stop_managing_ci(&self, task: &Task, number: u64) -> Result<(), String> {
        self.db(|s| s.put_setting(&policy_key(task, number), ""))
            .map_err(|e| e.to_string())
    }

    fn ci_policy(&self, task: &Task, number: u64) -> Result<Option<CiPolicy>, String> {
        self.db(|s| {
            s.get_setting(&policy_key(task, number))?
                .filter(|value| !value.is_empty())
                .map(|value| serde_json::from_str(&value).map_err(Into::into))
                .transpose()
        })
        .map_err(|e| e.to_string())
    }

    fn save_ci_policy(&self, task: &Task, number: u64, policy: &CiPolicy) -> Result<(), String> {
        self.db(|s| s.put_setting(&policy_key(task, number), &serde_json::to_string(policy)?))
            .map_err(|e| e.to_string())
    }

    pub(crate) fn enrol_task_ci(
        &self,
        task: &Task,
        pr: &PullRequest,
        since: i64,
    ) -> Result<(), String> {
        if !pr.draft {
            return Err("la forja no confirmó que el PR se creara en borrador".into());
        }
        self.save_ci_policy(
            task,
            pr.number,
            &CiPolicy {
                head: pr.head_sha.clone(),
                since,
                external_head: false,
                draft: true,
                manual: false,
                repairing: false,
                accepted_at: None,
                promotion: None,
            },
        )
    }

    async fn verified_ci(
        self: &Arc<Self>,
        task: &Task,
        policy: &CiPolicy,
        forge: &dyn Forge,
        repo: &RepoRef,
        pr: &PullRequest,
    ) -> Result<Option<bool>, String> {
        if policy.head != pr.head_sha || !green_summary(pr) {
            return Ok(None);
        }
        Ok(self
            .read_ci_evidence(task, forge, repo, pr)
            .await
            .ok()
            .flatten()
            .and_then(|(expected, checks)| {
                verified_run(policy, expected.as_deref().unwrap_or(&[]), &checks)
            }))
    }

    async fn read_ci_evidence(
        self: &Arc<Self>,
        task: &Task,
        forge: &dyn Forge,
        repo: &RepoRef,
        pr: &PullRequest,
    ) -> Result<Option<CiObservation>, ()> {
        let expected = match forge_call(
            "leer los controles obligatorios de la rama base",
            forge.required_ci_checks(repo, &pr.base),
        )
        .await
        {
            Ok(expected) => {
                self.clear_ci_outage(task, "forja-proteccion");
                expected
            }
            Err(_) => {
                self.observe_ci_wait(task, &pr.head_sha, "forja-proteccion");
                return Err(());
            }
        };
        if expected.is_none() {
            self.warn_task_ci(task, &pr.head_sha, "obligatorios",
                "La forja no informa de la protección de la rama base: no se puede confirmar que estén todos los controles.");
        }
        let evidence = match forge_call(
            "leer los contextos vigentes de CI",
            forge.ci_evidence(repo, &pr.head_sha),
        )
        .await
        {
            Ok(evidence) => {
                self.clear_ci_outage(task, "forja-contextos");
                evidence
            }
            Err(_) => {
                self.observe_ci_wait(task, &pr.head_sha, "forja-contextos");
                return Err(());
            }
        };
        Ok(evidence.map(|checks| (expected, checks)))
    }

    /// La reconciliación no puede volver a promover la cabecera anterior entre
    /// devolverla a borrador y publicar el siguiente push de omaBOT.
    pub(crate) async fn prepare_ci_push(
        self: &Arc<Self>,
        task: &Task,
    ) -> Result<Option<tokio::sync::MutexGuard<'static, ()>>, String> {
        let guard = SYNC_LOCK.lock().await;
        let Some(number) = task.pr_number else {
            return Ok(None);
        };
        let Some(mut policy) = self.ci_policy(task, number)? else {
            return Ok(None);
        };
        if policy.manual {
            return Ok(None);
        }
        if policy.promotion.as_ref().is_some_and(|p| p.awaiting_edit) {
            return Err("queda pendiente confirmar el resultado del cambio de título".into());
        }
        let (forge, repo, number) = self.dev_task_pr(task).await?;
        let pr = forge_call(
            "leer el PR antes de empujar",
            forge.get_pull_request(&repo, number),
        )
        .await?;
        if pr.state != ResourceState::Open || pr.merged {
            return Err("el PR ya no está abierto".into());
        }
        if (policy.repairing && pr.draft) || (!policy.repairing && pr.draft != policy.draft) {
            self.clear_ci_outage(task, "borrador-inestable");
            policy.manual = true;
            policy.repairing = false;
            policy.promotion = None;
            self.save_ci_policy(task, number, &policy)?;
            self.warn_draft_unowned(task, &pr);
            return Ok(None);
        }
        if !pr.draft {
            if policy.repairing {
                return Err(
                    "queda pendiente devolver el PR a borrador en el siguiente sondeo".into(),
                );
            }
            match forge_call(
                "devolver el PR a borrador antes de empujar",
                forge.change_managed_draft(&repo, &pr),
            )
            .await
            {
                Ok(DraftChange::Applied(pr)) if pr.draft => {}
                Ok(DraftChange::Applied(_)) | Ok(DraftChange::Rejected) => {
                    return Err("la forja no confirmó el borrador antes del push".into());
                }
                Ok(DraftChange::Stale) => {
                    return Err(
                        "el PR cambió antes de devolverlo a borrador; vuelve a intentar el push"
                            .into(),
                    );
                }
                Err(error) => return Err(error),
            }
        }
        policy.draft = true;
        policy.repairing = false;
        policy.promotion = None;
        self.save_ci_policy(task, number, &policy)?;
        Ok(Some(guard))
    }

    pub(crate) fn note_ci_push(&self, task: &Task, sha: &str, since: i64) -> Result<(), String> {
        let Some(number) = task.pr_number else {
            return Ok(());
        };
        let Some(mut policy) = self.ci_policy(task, number)? else {
            return Ok(());
        };
        if !policy.manual {
            policy.head = sha.to_owned();
            policy.since = since;
            policy.external_head = false;
            policy.accepted_at = None;
            policy.promotion = None;
            self.save_ci_policy(task, number, &policy)?;
        }
        Ok(())
    }

    pub(crate) fn warn_task_ci(
        self: &Arc<Self>,
        task: &Task,
        head: &str,
        kind: &str,
        detail: &str,
    ) {
        let Some(front) = self.db(|s| s.front_bot()).ok().flatten() else {
            return;
        };
        let key = format!("ci-aviso:{head}:{kind}");
        if !matches!(
            self.db(|s| s.note_pr_feedback(task.id, &key, "ci_aviso")),
            Ok(true)
        ) {
            return;
        }
        let number = task.pr_number.unwrap_or_default();
        let text = format!(
            "PR #{number} de «{}», cabecera {}: {detail} Este aviso no gasta un intento.",
            task.title,
            head.get(..7).unwrap_or(head)
        );
        if let Err(e) = self.post_notice(&front, text, false) {
            tracing::warn!(task = %task.id, "no se pudo avisar del estado de CI: {e}");
        }
    }

    fn warn_draft_unowned(self: &Arc<Self>, task: &Task, pr: &PullRequest) {
        self.warn_task_ci(task, "—", "borrador-manual",
            &format!("No consta que omaBOT haya puesto el estado de borrador actual del PR #{}. No lo cambiará.", pr.number));
    }

    pub(crate) fn observe_task_ci(self: &Arc<Self>, task: &Task, pr: &PullRequest) {
        let present = pr.checks.is_some_and(|counts| counts.total > 0);
        if !present || pr.ci_status == Some(CiStatus::Pending) {
            self.observe_ci_wait(
                task,
                &pr.head_sha,
                if present { "en-curso" } else { "sin-controles" },
            );
        }
    }

    pub(crate) fn observe_ci_wait(self: &Arc<Self>, task: &Task, head: &str, reason: &str) {
        self.observe_ci_wait_at(task, head, reason, now_ms());
    }

    pub(in crate::hub) fn clear_ci_outage(&self, task: &Task, reason: &str) {
        let _ = self.db(|s| s.clear_pr_feedback(task.id, &format!("ci_espera_{reason}")));
    }

    pub(in crate::hub) fn observe_ci_wait_at(
        self: &Arc<Self>,
        task: &Task,
        head: &str,
        reason: &str,
        now: i64,
    ) {
        let key = if reason.starts_with("forja") {
            format!("ci-caida:{reason}:{head}")
        } else {
            format!("ci-espera:{reason}:{head}")
        };
        let (limit, detail) = match reason {
            "en-curso" => (
                RUNNING_MS,
                "La CI sigue en cola o en marcha tras 90 minutos.",
            ),
            "forja" | "forja-proteccion" | "forja-contextos" | "forja-checks" => (
                NO_CHECKS_MS,
                "No se pudo consultar la forja o la CI en 15 minutos.",
            ),
            "borrador-inestable" => (
                NO_CHECKS_MS,
                "El PR sigue cambiando antes de poder restaurar el borrador tras 15 minutos. La fusión sigue bloqueada mientras la restauración esté pendiente.",
            ),
            _ => (
                NO_CHECKS_MS,
                "La forja sigue sin mostrar ningún control de CI tras 15 minutos. Sin uno en verde omaBOT no ofrece fusionar: si este repositorio no tiene CI, la persona puede revisar el PR y fusionarlo en la forja.",
            ),
        };
        let kind = if reason.starts_with("forja") || reason == "borrador-inestable" {
            format!("ci_espera_{reason}")
        } else {
            "ci_espera".into()
        };
        let since = self.db(|s| {
            s.note_pr_feedback(task.id, &key, &kind)?;
            s.pr_feedback_since(task.id, &key)
        });
        if since
            .ok()
            .flatten()
            .is_some_and(|since| now.saturating_sub(since) >= limit)
        {
            let notice = if reason.starts_with("forja") {
                "forja"
            } else {
                reason
            };
            self.warn_task_ci(task, head, notice, detail);
        }
    }

    /// Reconcilia solo la cabecera observada. Devuelve si es seguro ofrecer la
    /// fusión. La forja no ofrece una edición del borrador condicionada al SHA.
    pub(crate) async fn reconcile_ci_draft(
        self: &Arc<Self>,
        task: &Task,
        forge: &dyn Forge,
        repo: &RepoRef,
        pr: &PullRequest,
    ) -> Result<bool, String> {
        let Some(mut policy) = self.ci_policy(task, pr.number)? else {
            self.warn_draft_unowned(task, pr);
            self.observe_task_ci(task, pr);
            let observed = CiPolicy {
                head: pr.head_sha.clone(),
                since: 0,
                external_head: false,
                draft: pr.draft,
                manual: true,
                repairing: false,
                accepted_at: None,
                promotion: None,
            };
            let verified = self.verified_ci(task, &observed, forge, repo, pr).await?;
            return Ok(!pr.draft && verified.is_some());
        };
        if policy.promotion.as_ref().is_some_and(|p| p.awaiting_edit)
            && !self.confirm_ci_title_edit(task, pr, &mut policy)?
        {
            return Ok(false);
        }
        if (policy.repairing && (policy.manual || pr.draft))
            || (!policy.repairing && pr.draft != policy.draft)
        {
            self.clear_ci_outage(task, "borrador-inestable");
            policy.manual = true;
            policy.repairing = false;
            policy.promotion = None;
            self.warn_draft_unowned(task, pr);
        }
        if policy.head != pr.head_sha {
            // Una restauración aplazada no se transfiere a otra cabecera.
            self.clear_ci_outage(task, "borrador-inestable");
            policy.repairing = false;
            policy.head = pr.head_sha.clone();
            policy.since = now_ms();
            policy.external_head = true;
            policy.accepted_at = None;
            if policy.promotion.take().is_some() && !policy.manual && !pr.draft {
                policy.repairing = true;
            }
        }
        self.save_ci_policy(task, pr.number, &policy)?;

        if policy.repairing {
            return self
                .restore_ci_draft(task, forge, repo, pr, &mut policy, false)
                .await;
        }
        if policy.promotion.is_some() {
            return self
                .finish_ci_promotion(task, forge, repo, pr, &mut policy)
                .await;
        }
        let Some(new_run) = self.verified_ci(task, &policy, forge, repo, pr).await? else {
            if let Some(at) = policy.accepted_at.take() {
                policy.since = policy.since.max(at.saturating_add(1));
            }
            self.save_ci_policy(task, pr.number, &policy)?;
            if pr.ci_status != Some(CiStatus::Failure) {
                self.observe_task_ci(task, pr);
            }
            if green_summary(pr) {
                self.warn_task_ci(
                    task,
                    &pr.head_sha,
                    "contextos",
                    if policy.external_head {
                        "No hay evidencia completa y vigente para esta cabecera publicada fuera de omaBOT. Relanza la CI si los controles arrancaron antes de que el daemon detectara el push."
                    } else {
                        "No hay evidencia completa y vigente de los controles de esta cabecera."
                    },
                );
            }
            if policy.manual {
                return Ok(false);
            }
            return self
                .restore_ci_draft(task, forge, repo, pr, &mut policy, false)
                .await;
        };
        if !pr.draft {
            if new_run {
                if let Some(at) = policy.accepted_at {
                    policy.since = policy.since.max(at.saturating_add(1));
                }
                policy.accepted_at = Some(now_ms());
                self.save_ci_policy(task, pr.number, &policy)?;
            }
            return Ok(true);
        }
        if policy.manual {
            return Ok(false);
        }
        let current = forge_call(
            "verificar la CI de la cabecera",
            forge.get_pull_request(repo, pr.number),
        )
        .await?;
        if !current.draft
            || current.merged
            || current.state != ResourceState::Open
            || policy.head != current.head_sha
            || !green_summary(&current)
        {
            return Ok(false);
        }
        let Ok(Some((required, evidence))) =
            self.read_ci_evidence(task, forge, repo, &current).await
        else {
            return Ok(false);
        };
        if verified_run(&policy, required.as_deref().unwrap_or(&[]), &evidence).is_none() {
            return Ok(false);
        }
        if forge.kind() == ForgeKind::Gitea
            && current.base == "main"
            && let Some(title) = current.title.strip_prefix("WIP: ")
            && let Some(green) = promotion_snapshot(&current, &evidence)
        {
            let mut expected = current.clone();
            expected.title = title.trim_start().to_owned();
            policy.promotion = Some(Promotion {
                edited_at: now_ms(),
                metadata: pr_metadata(&expected),
                green,
                awaiting_edit: true,
            });
            self.save_ci_policy(task, pr.number, &policy)?;
        }
        let change = forge_call(
            "pasar el PR a listo tras la CI",
            forge.change_managed_draft(repo, &current),
        )
        .await;
        let ready = match change {
            Ok(DraftChange::Applied(ready)) => ready,
            Ok(DraftChange::Stale) => {
                if policy.promotion.take().is_some() {
                    self.save_ci_policy(task, pr.number, &policy)?;
                }
                return Ok(false);
            }
            Ok(DraftChange::Rejected) => {
                if let Some(promotion) = policy.promotion.take() {
                    // No repite el intento con la misma evidencia tras un rechazo.
                    policy.since = promotion.green.values().fold(policy.since, |since, check| {
                        since.max(check.at.saturating_add(1))
                    });
                    self.save_ci_policy(task, pr.number, &policy)?;
                }
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        if policy.promotion.is_some() {
            let confirmed = forge_call(
                "confirmar la promoción y la CI",
                forge.get_pull_request(repo, pr.number),
            )
            .await?;
            if !self.confirm_ci_title_edit(task, &confirmed, &mut policy)? {
                return Ok(false);
            }
            return self
                .finish_ci_promotion(task, forge, repo, &confirmed, &mut policy)
                .await;
        }
        if !ready.draft {
            policy.repairing = true;
            self.save_ci_policy(task, pr.number, &policy)?;
        }
        if ready.head_sha != current.head_sha
            || ready.draft
            || ready.merged
            || ready.state != ResourceState::Open
        {
            return self
                .restore_ci_draft(task, forge, repo, &ready, &mut policy, false)
                .await;
        }
        let confirmed = forge_call(
            "confirmar la promoción y la CI",
            forge.get_pull_request(repo, pr.number),
        )
        .await?;
        if confirmed.draft
            || confirmed.merged
            || confirmed.state != ResourceState::Open
            || self
                .verified_ci(task, &policy, forge, repo, &confirmed)
                .await?
                .is_none()
        {
            return self
                .restore_ci_draft(task, forge, repo, &confirmed, &mut policy, false)
                .await;
        }
        policy.draft = false;
        policy.repairing = false;
        policy.accepted_at = Some(now_ms());
        self.save_ci_policy(task, pr.number, &policy)?;
        let _ = self.db(|s| s.clear_pr_feedback(task.id, "ci_espera"));
        Ok(true)
    }

    fn confirm_ci_title_edit(
        self: &Arc<Self>,
        task: &Task,
        pr: &PullRequest,
        policy: &mut CiPolicy,
    ) -> Result<bool, String> {
        let Some(promotion) = policy.promotion.as_mut() else {
            return Ok(false);
        };
        if !pr.draft
            && pr.state == ResourceState::Open
            && !pr.merged
            && policy.head == pr.head_sha
            && promotion.metadata == pr_metadata(pr)
        {
            promotion.awaiting_edit = false;
            policy.draft = false;
            self.save_ci_policy(task, pr.number, policy)?;
            return Ok(true);
        }
        // El resultado no coincide con nuestra intención. Conserva el estado
        // remoto y no permitas aprobarlo con la evidencia anterior a la edición.
        policy.since = promotion.green.values().fold(
            policy.since.max(promotion.edited_at.saturating_add(1)),
            |since, check| since.max(check.at.saturating_add(1)),
        );
        policy.accepted_at = None;
        policy.draft = pr.draft;
        policy.manual = true;
        policy.promotion = None;
        self.save_ci_policy(task, pr.number, policy)?;
        if pr.draft {
            self.warn_task_ci(task, "—", "borrador-manual",
                "No se pudo confirmar la edición del título y se conserva el borrador. Si quieres pasar el PR a listo, quita la marca de borrador a mano y relanza la CI.");
        } else {
            self.warn_draft_unowned(task, pr);
        }
        Ok(false)
    }

    async fn finish_ci_promotion(
        self: &Arc<Self>,
        task: &Task,
        forge: &dyn Forge,
        repo: &RepoRef,
        pr: &PullRequest,
        policy: &mut CiPolicy,
    ) -> Result<bool, String> {
        let Some(promotion) = policy.promotion.as_ref() else {
            return Ok(false);
        };
        let metadata_changed = promotion.metadata != pr_metadata(pr);
        let result = if pr.head_sha == policy.head
            && !pr.merged
            && pr.state == ResourceState::Open
            && !metadata_changed
            && pr.ci_status != Some(CiStatus::Failure)
        {
            match self.read_ci_evidence(task, forge, repo, pr).await {
                Ok(Some((required, evidence))) => {
                    promotion.classify(pr, required.as_deref(), &evidence)
                }
                Ok(None) => PromotionCi::Invalid,
                // El error ya tiene su propio reloj de aviso. No acredita ni
                // invalida la ejecución y la aprobación sigue bloqueada.
                Err(()) => {
                    self.observe_task_ci(task, pr);
                    return Ok(false);
                }
            }
        } else {
            PromotionCi::Invalid
        };
        match result {
            PromotionCi::Waiting => {
                self.observe_task_ci(task, pr);
                Ok(false)
            }
            PromotionCi::Green => {
                policy.promotion = None;
                policy.accepted_at = Some(now_ms());
                self.save_ci_policy(task, pr.number, policy)?;
                let _ = self.db(|s| s.clear_pr_feedback(task.id, "ci_espera"));
                Ok(true)
            }
            PromotionCi::Invalid => {
                // La restauración también edita el título. Su verde aislado no debe
                // volver a promover el mismo SHA con el resto de la CI anterior.
                policy.since = promotion
                    .green
                    .values()
                    .fold(policy.since.max(promotion.edited_at), |since, at| {
                        since.max(at.at.saturating_add(1))
                    });
                policy.promotion = None;
                policy.accepted_at = None;
                self.restore_ci_draft(task, forge, repo, pr, policy, metadata_changed)
                    .await
            }
        }
    }

    async fn restore_ci_draft(
        self: &Arc<Self>,
        task: &Task,
        forge: &dyn Forge,
        repo: &RepoRef,
        pr: &PullRequest,
        policy: &mut CiPolicy,
        metadata_changed: bool,
    ) -> Result<bool, String> {
        if policy.repairing && pr.draft {
            policy.repairing = false;
            policy.manual = true;
            self.save_ci_policy(task, pr.number, policy)?;
            self.warn_draft_unowned(task, pr);
            return Ok(false);
        }
        if !pr.draft && !pr.merged && pr.state == ResourceState::Open {
            // Una escritura sin respuesta no permite distinguir el estado que
            // dejamos del que pudo poner una persona después. Si se interrumpe
            // el proceso, el próximo sondeo debe dejar de editar.
            policy.repairing = true;
            policy.manual = true;
            self.save_ci_policy(task, pr.number, policy)?;
            let draft = forge_call(
                "devolver el PR a borrador",
                forge.change_managed_draft(repo, pr),
            )
            .await;
            let (confirmed, report_metadata) = match draft {
                Ok(DraftChange::Applied(changed)) => (changed.draft, changed.draft),
                Ok(DraftChange::Stale) => {
                    policy.manual = false;
                    self.save_ci_policy(task, pr.number, policy)?;
                    self.observe_ci_wait(task, &pr.head_sha, "borrador-inestable");
                    return Ok(false);
                }
                Ok(DraftChange::Rejected) => (false, true),
                Err(_) => (false, false),
            };
            self.clear_ci_outage(task, "borrador-inestable");
            if metadata_changed && report_metadata {
                self.warn_task_ci(
                    task,
                    &pr.head_sha,
                    "promocion-metadatos",
                    "Los metadatos del PR cambiaron durante la promoción. Relanza todos los controles de CI de esta cabecera, no solo «Convenciones de PR».",
                );
            }
            if !confirmed {
                policy.repairing = false;
                self.save_ci_policy(task, pr.number, policy)?;
                self.warn_draft_unowned(task, pr);
                return Ok(false);
            }
            policy.manual = false;
        }
        policy.draft = true;
        policy.repairing = false;
        self.save_ci_policy(task, pr.number, policy)?;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_success_does_not_count_if_the_same_check_was_skipped_later() {
        let policy = CiPolicy {
            head: "sha".into(),
            since: 0,
            external_head: false,
            draft: true,
            manual: false,
            repairing: false,
            accepted_at: None,
            promotion: None,
        };
        let check = |state, at: Option<&str>| CiEvidence {
            name: "Rust".into(),
            state,
            started_at: at.map(Into::into),
            gitea_job: None,
        };
        let (early, late) = ("2026-01-01T10:00:00Z", "2026-01-01T10:05:00Z");
        for (success, skipped, expected) in [
            (Some(early), Some(late), None),
            (Some(early), Some(early), None),
            (Some(early), None, None),
            (Some(late), Some(early), Some(true)),
        ] {
            let mut evidence = vec![
                check(CheckState::Success, success),
                check(CheckState::Skipped, skipped),
            ];
            assert_eq!(verified_run(&policy, &[], &evidence), expected);
            evidence.reverse();
            assert_eq!(verified_run(&policy, &[], &evidence), expected);
        }

        // Con tres ejecuciones decide la última, en cualquier orden de entrega.
        let last = "2026-01-01T10:10:00Z";
        for (states, expected) in [
            (
                [
                    CheckState::Success,
                    CheckState::Skipped,
                    CheckState::Success,
                ],
                Some(true),
            ),
            (
                [
                    CheckState::Skipped,
                    CheckState::Success,
                    CheckState::Skipped,
                ],
                None,
            ),
        ] {
            let mut evidence: Vec<_> = states
                .into_iter()
                .zip([early, late, last])
                .map(|(state, at)| check(state, Some(at)))
                .collect();
            assert_eq!(verified_run(&policy, &[], &evidence), expected);
            // Si la base lo exige, varios resultados del mismo nombre siguen sin valer.
            assert_eq!(verified_run(&policy, &["Rust".into()], &evidence), None);
            evidence.reverse();
            assert_eq!(verified_run(&policy, &[], &evidence), expected);
            assert_eq!(verified_run(&policy, &["Rust".into()], &evidence), None);
        }
    }

    #[test]
    fn unknown_protection_rejects_missing_named_evidence() {
        // The forge adapters return None when a status row has no valid name. With no
        // visible branch protection, that missing evidence must still block the gate.
        let expected: Option<Vec<String>> = None;
        let evidence: Option<Vec<CiEvidence>> = None;
        assert!(
            verified_checks(
                expected.as_deref().unwrap_or(&[]),
                evidence.as_deref().unwrap_or(&[])
            )
            .is_none()
        );
    }
}
