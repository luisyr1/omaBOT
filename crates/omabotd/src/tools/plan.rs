//! `plan_issues` (#47): de una petición a un plan y del plan a issues enlazadas en la forja.
//! La da la capacidad `coordination`.
//!
//! 1. Valida el plan: cada issue con las secciones de la plantilla (título, contexto, qué hay
//!    que hacer y criterios de aceptación), prioridad conocida y dependencias que existen y no
//!    forman ciclos.
//! 2. Pide confirmación a la persona con `ask_human`, con el plan entero en la pregunta. Sin un
//!    «sí» no se crea nada. `OMABOT_PLAN_AUTO_CONFIRM=1` permite saltársela cuando el modelo
//!    lo pide (`confirm: false`); con una lista de repositorios, en esos no se pregunta. Por
//!    defecto está desactivado.
//! 3. Crea las issues en orden topológico (primero las dependencias) y escribe en cada una
//!    `- Depende de #N` con los números reales ya creados, que es lo que lee `issue_next`.
//! 4. Las etiqueta (`bot-ready` o `necesita-humano`, y `prio:pN`) y devuelve un resumen en
//!    Markdown con enlaces para el chat.

use std::collections::HashMap;
use std::time::Duration;

use omabot_proto::{QuestionId, QuestionState, TurnOrigin, Urgency};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::forge::{Items, create_labeled_issue, issue_body, repo_for};
use super::{
    forge::with_timeout,
    registry::{Tool, ToolCtx, ToolOutput, parse_args},
};
use crate::assign::{LABEL_NEEDS_HUMAN, LABEL_READY};
use crate::hub::{AskOptions, AskOutcome};

/// Issues por plan, como mucho.
const MAX_ITEMS: usize = 30;
/// Largo máximo de la clave de una issue del plan.
const MAX_KEY: usize = 40;
/// Prioridad por defecto (`prio:p2`).
const DEFAULT_PRIORITY: u8 = 2;
/// Espera por defecto y máxima de la confirmación (como `ask_human`).
const ASK_DEFAULT_S: u64 = 900;
const ASK_MAX_S: u64 = 3600;
/// Largo máximo del plan en la pregunta (el de una pregunta es 8000).
const MAX_QUESTION: usize = 7000;
/// Opciones de la pregunta de confirmación.
const YES: &str = "Sí, créalas";
const NO: &str = "No";

/// Configuración de `plan_issues` (variables de entorno, como el resto del daemon).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlanConfig {
    /// `OMABOT_PLAN_AUTO_CONFIRM=1`: crear sin preguntar si el modelo pide `confirm: false`.
    /// Desactivado por defecto: siempre se pregunta.
    pub auto_confirm: bool,
    /// `OMABOT_PLAN_AUTO_CONFIRM=propietario/nombre,…`: repositorios en los que la persona ha
    /// delegado crear issues. No se pregunta, salvo que el modelo lo pida o que el turno venga
    /// de una rutina, de un suceso de la forja o de la API.
    pub repos: Vec<String>,
}

impl PlanConfig {
    pub fn from_env() -> Self {
        Self::parse(&std::env::var("OMABOT_PLAN_AUTO_CONFIRM").unwrap_or_default())
    }

    fn parse(value: &str) -> Self {
        let value = value.trim();
        Self {
            auto_confirm: matches!(value, "1" | "true" | "on" | "sí" | "si"),
            repos: value
                .split(',')
                .map(str::trim)
                .filter(|r| r.contains('/'))
                .map(str::to_lowercase)
                .collect(),
        }
    }

    /// Como [`PlanConfig::skips_question`], en el turno en curso: sin saber quién lo lanzó no
    /// vale la delegación (#1665).
    fn skips_in_turn(
        &self,
        repo: &str,
        confirm: Option<bool>,
        info: &crate::hub::origin::TurnInfo,
    ) -> bool {
        !info.unknown && self.skips_question(repo, confirm, info.origin)
    }

    fn skips_question(
        &self,
        repo: &str,
        confirm: Option<bool>,
        origin: Option<TurnOrigin>,
    ) -> bool {
        let delegated = self.repos.contains(&repo.to_lowercase())
            && confirm != Some(true)
            && !matches!(
                origin,
                Some(TurnOrigin::Api | TurnOrigin::Routine | TurnOrigin::Event)
            );
        delegated || (self.auto_confirm && confirm == Some(false))
    }
}

pub fn tools() -> Vec<Tool> {
    vec![plan_issues(), issue_update()]
}

const UPDATE_START: &str = "<!-- omabot-planner:start -->";
const UPDATE_END: &str = "<!-- omabot-planner:end -->";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    number: u64,
    body: String,
    #[serde(default)]
    labels: Vec<String>,
    /// False (por defecto) solo presenta propuesta; requiere true explícito para escribir.
    #[serde(default)]
    apply: bool,
    repo: Option<String>,
    plugin: Option<String>,
}

fn merge_planner_body(original: &str, proposal: &str) -> String {
    let block = format!("{UPDATE_START}\n{}\n{UPDATE_END}", proposal.trim());
    if let Some(start) = original.find(UPDATE_START)
        && let Some(relative_end) = original[start..].find(UPDATE_END)
    {
        let end = start + relative_end + UPDATE_END.len();
        return format!("{}{}{}", &original[..start], block, &original[end..]);
    }
    if original.trim().is_empty() {
        block
    } else {
        format!("{original}\n\n{block}")
    }
}

fn safe_add_labels(current: &omabot_forge::Issue, proposed: Vec<String>) -> Vec<String> {
    let decision_open = current.has_label("necesita-humano");
    proposed
        .into_iter()
        .map(|label| label.trim().to_owned())
        .filter(|label| !label.is_empty())
        // `en-curso` lo gestiona el flujo que inicia el trabajo, nunca el planificador.
        .filter(|label| !label.eq_ignore_ascii_case("en-curso"))
        .filter(|label| {
            !(decision_open && label.eq_ignore_ascii_case(LABEL_READY))
                && !current
                    .labels
                    .iter()
                    .any(|old| old.eq_ignore_ascii_case(label))
        })
        .collect()
}

fn issue_revision_equal(a: &omabot_forge::Issue, b: &omabot_forge::Issue) -> bool {
    a.revision == b.revision
        && a.title == b.title
        && a.body == b.body
        && a.state == b.state
        && a.labels == b.labels
}

#[async_trait::async_trait]
trait IssueUpdateForge: Send + Sync {
    fn kind(&self) -> omabot_forge::ForgeKind {
        omabot_forge::ForgeKind::GitHub
    }
    async fn get(
        &self,
        repo: &omabot_forge::RepoRef,
        number: u64,
    ) -> omabot_forge::Result<omabot_forge::Issue>;
    async fn update_body_if_version(
        &self,
        repo: &omabot_forge::RepoRef,
        number: u64,
        body: &str,
        content_version: i64,
    ) -> omabot_forge::Result<()>;
    async fn update_body(
        &self,
        repo: &omabot_forge::RepoRef,
        number: u64,
        body: &str,
    ) -> omabot_forge::Result<()>;
    async fn add_labels(
        &self,
        repo: &omabot_forge::RepoRef,
        number: u64,
        labels: &[String],
    ) -> omabot_forge::Result<()>;
}

#[async_trait::async_trait]
impl<F: omabot_forge::Forge + ?Sized> IssueUpdateForge for F {
    fn kind(&self) -> omabot_forge::ForgeKind {
        omabot_forge::Forge::kind(self)
    }
    async fn get(
        &self,
        repo: &omabot_forge::RepoRef,
        number: u64,
    ) -> omabot_forge::Result<omabot_forge::Issue> {
        self.get_issue(repo, number).await
    }
    async fn update_body_if_version(
        &self,
        repo: &omabot_forge::RepoRef,
        number: u64,
        body: &str,
        content_version: i64,
    ) -> omabot_forge::Result<()> {
        omabot_forge::Forge::update_issue_body_if_version(self, repo, number, body, content_version)
            .await
            .map(|_| ())
    }
    async fn update_body(
        &self,
        repo: &omabot_forge::RepoRef,
        number: u64,
        body: &str,
    ) -> omabot_forge::Result<()> {
        omabot_forge::Forge::update_issue(self, repo, number, Some(body))
            .await
            .map(|_| ())
    }
    async fn add_labels(
        &self,
        repo: &omabot_forge::RepoRef,
        number: u64,
        labels: &[String],
    ) -> omabot_forge::Result<()> {
        omabot_forge::Forge::add_labels(self, repo, number, labels)
            .await
            .map(|_| ())
    }
}

async fn update_issue_safely<F: IssueUpdateForge + ?Sized>(
    forge: &F,
    repo: &omabot_forge::RepoRef,
    number: u64,
    proposal: &str,
    requested_labels: Vec<String>,
    apply: bool,
) -> Result<ToolOutput, String> {
    if requested_labels
        .iter()
        .any(|label| label.trim().eq_ignore_ascii_case("en-curso"))
    {
        return Err(format!(
            "La etiqueta en-curso la gestiona el flujo que inicia el trabajo; no se modificó la issue #{number}."
        ));
    }
    let current = with_timeout("no se pudo leer la issue", forge.get(repo, number)).await?;
    if current.state != omabot_forge::ResourceState::Open
        || current.has_label("en-curso")
        || current.has_label("necesita-humano")
    {
        return Err(format!(
            "La issue #{number} está cerrada, en-curso o necesita-humano; no se ha propuesto ningún cambio."
        ));
    }
    let desired_body = merge_planner_body(current.body.as_deref().unwrap_or(""), proposal);
    let labels = safe_add_labels(&current, requested_labels);
    let body_changed = desired_body != current.body.as_deref().unwrap_or("");
    if !apply {
        let diff = proposal
            .lines()
            .map(|line| format!("+ {line}\n"))
            .collect::<String>();
        return Ok(ToolOutput::text(format!(
            "Propuesta para #{number}:\n```diff\n{diff}```\nAñadir etiquetas: {}.",
            labels.join(", ")
        ))
        .with_data(
            json!({"status":"proposed","number":number,"body":desired_body,"labels":labels}),
        ));
    }
    let latest = with_timeout("no se pudo verificar la revisión", forge.get(repo, number)).await?;
    if latest.state != omabot_forge::ResourceState::Open
        || latest.has_label("en-curso")
        || latest.has_label("necesita-humano")
    {
        return Err(format!(
            "La issue #{number} pasó a en-curso o dejó de estar abierta; se detuvo la actualización."
        ));
    }
    if !issue_revision_equal(&current, &latest) {
        return Err(format!(
            "Conflicto al actualizar #{number}: cambió updated_at o el contenido desde la lectura. Se volvió a leer; prepara una nueva propuesta."
        ));
    }
    if body_changed {
        let before_body = with_timeout(
            "no se pudo revalidar antes de actualizar el cuerpo",
            forge.get(repo, number),
        )
        .await?;
        if before_body.state != omabot_forge::ResourceState::Open
            || before_body.has_label("en-curso")
            || before_body.has_label("necesita-humano")
            || !issue_revision_equal(&current, &before_body)
        {
            return Err(format!(
                "Conflicto al actualizar #{number}: la issue cambió antes de escribir el cuerpo; no se modificó."
            ));
        }
        if let Some(content_version) = current.content_version {
            // Gitea aplica atómicamente content_version en el PATCH.
            with_timeout(
                "no se pudo actualizar el cuerpo",
                forge.update_body_if_version(repo, number, &desired_body, content_version),
            )
            .await?;
        } else if forge.kind() == omabot_forge::ForgeKind::GitHub {
            // GitHub no documenta una precondición condicional para este PATCH. La relectura
            // reduce la ventana de carrera; la escritura aún puede solaparse con otra edición.
            with_timeout(
                "no se pudo actualizar el cuerpo",
                forge.update_body(repo, number, &desired_body),
            )
            .await?;
        } else {
            return Err("La forja Gitea no devolvió content_version; se detuvo la actualización condicional.".into());
        }
    }
    let after_write = with_timeout(
        "no se pudo verificar la actualización",
        forge.get(repo, number),
    )
    .await?;
    let concurrent_edit = after_write.body.as_deref() != Some(desired_body.as_str())
        || after_write.title != current.title
        || after_write.state != omabot_forge::ResourceState::Open
        || after_write.labels != current.labels;
    if concurrent_edit {
        return Ok(ToolOutput::text(format!("Actualización de #{number} aplicada, pero la relectura detectó una posible edición ajena. Revisa la issue antes de reintentar."))
            .with_data(json!({"status":"possible_concurrent_edit","number":number})));
    }
    if !labels.is_empty() {
        let before_labels = with_timeout(
            "no se pudo revalidar antes de actualizar etiquetas",
            forge.get(repo, number),
        )
        .await?;
        if before_labels.state != omabot_forge::ResourceState::Open
            || before_labels.has_label("en-curso")
            || before_labels.has_label("necesita-humano")
            || before_labels.title != current.title
            || before_labels.labels != current.labels
            || before_labels.body.as_deref() != Some(desired_body.as_str())
        {
            return Err(format!(
                "Conflicto al actualizar #{number}: la issue cambió antes de añadir etiquetas; se detuvo la actualización."
            ));
        }
    }
    if !labels.is_empty()
        && let Err(error) = with_timeout(
            "no se pudieron actualizar las etiquetas",
            forge.add_labels(repo, number, &labels),
        )
        .await
    {
        let verified = with_timeout(
            "no se pudo verificar el resultado parcial",
            forge.get(repo, number),
        )
        .await?;
        return Ok(ToolOutput::text(format!("Actualización parcial de #{number}: el cuerpo {}. Falló la actualización de etiquetas ({error}). Se releyó la issue; etiquetas actuales: {}. Verifica antes de reintentar.", if body_changed { "se guardó" } else { "ya coincidía" }, verified.labels.join(", ")))
            .with_data(json!({"status":"partial","number":number,"labels":verified.labels})));
    }
    Ok(ToolOutput::text(format!("Propuesta aplicada a #{number}; se conservaron las etiquetas preexistentes y el resto del cuerpo."))
        .with_data(json!({"status":"applied","number":number})))
}

fn issue_update() -> Tool {
    Tool::new(
        "issue_update",
        "Prepara una propuesta para completar una issue abierta. Muestra el cambio de cuerpo y etiquetas; solo escribe con apply=true explícito. Conserva el cuerpo existente y añade/reemplaza un bloque propio. Nunca modifica issues en-curso ni necesita-humano. Gitea usa PATCH condicional con content_version; GitHub se relee justo antes y después, pero su PATCH no ofrece precondición documentada y conserva un riesgo residual de carrera. Si la relectura detecta una edición ajena, lo avisa.",
        json!({
            "type": "object",
            "properties": {
                "number": {"type": "integer", "minimum": 1},
                "body": {"type": "string", "description": "Texto propuesto para el bloque del planificador; no reemplaza el cuerpo original."},
                "labels": {"type": "array", "items": {"type": "string"}, "description": "Etiquetas que se añadirán; nunca se quitan las existentes."},
                "apply": {"type": "boolean", "default": false, "description": "Solo true explícito permite aplicar la propuesta."},
                "repo": {"type": "string"},
                "plugin": {"type": "string"}
            },
            "required": ["number", "body"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: UpdateArgs = parse_args(args.clone())?;
            let (forge, plugin) = ctx
                .hub
                .forge_for(&ctx.bot, a.plugin.as_deref())
                .await
                .map_err(|(_, m)| m)?;
            let repo = repo_for(a.repo, &plugin)?;
            ctx.hub
                .check_outflow_with_plugin(
                    &ctx.bot,
                    "issue_update",
                    &args,
                    ctx.round,
                    Some(&plugin),
                )
                .await?;
            ctx.hub
                .check_forge_destination(&ctx.bot, a.plugin.as_deref(), &plugin)?;
            update_issue_safely(forge.as_ref(), &repo, a.number, &a.body, a.labels, a.apply).await
        },
    )
}

// ───────────────────────────── Validación ─────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemArgs {
    #[serde(default)]
    key: Option<String>,
    title: String,
    context: String,
    todo: Items,
    acceptance: Items,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    priority: Option<String>,
    #[serde(default)]
    needs_human: bool,
    #[serde(default)]
    labels: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanArgs {
    plan: Vec<ItemArgs>,
    #[serde(default)]
    confirm: Option<bool>,
    #[serde(default)]
    question_id: Option<QuestionId>,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    plugin: Option<String>,
    #[serde(default)]
    timeout_s: Option<u64>,
}

/// Una issue del plan ya validada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Planned {
    pub key: String,
    pub title: String,
    pub context: String,
    pub todo: Vec<String>,
    pub acceptance: Vec<String>,
    pub notes: Option<String>,
    /// Dependencias dentro del plan (posiciones en él).
    pub depends_on: Vec<usize>,
    /// Dependencias de issues que ya existen (`#N`).
    pub depends_on_existing: Vec<u64>,
    /// 0 (`prio:p0`) … 3 (`prio:p3`).
    pub priority: u8,
    pub needs_human: bool,
    pub labels: Vec<String>,
}

impl Planned {
    /// Etiquetas que llevará: estado (`bot-ready` o `necesita-humano`), prioridad y las demás.
    pub fn all_labels(&self) -> Vec<String> {
        let status = if self.needs_human {
            LABEL_NEEDS_HUMAN
        } else {
            LABEL_READY
        };
        let mut out = vec![status.to_owned(), format!("prio:p{}", self.priority)];
        for l in &self.labels {
            let lower = l.to_ascii_lowercase();
            // El estado y la prioridad los decide el plan, no una etiqueta suelta.
            if lower == LABEL_READY || lower == LABEL_NEEDS_HUMAN || lower.starts_with("prio:") {
                continue;
            }
            if !out.contains(l) {
                out.push(l.clone());
            }
        }
        out
    }
}

/// `p1`, `P1`, `prio:p1` o `1` → 1.
fn parse_priority(p: &str) -> Option<u8> {
    let p = p.trim().to_ascii_lowercase();
    let p = p.strip_prefix("prio:").unwrap_or(&p);
    let p = p.strip_prefix('p').unwrap_or(p);
    p.parse::<u8>().ok().filter(|n| *n <= 3)
}

/// Valida el plan y devuelve sus issues y el orden en que hay que crearlas (topológico: cada
/// una después de sus dependencias y, a igualdad, en el orden del plan). Junta todos los
/// errores en un solo mensaje para que el modelo los arregle de una vez.
fn validate(items: Vec<ItemArgs>) -> Result<(Vec<Planned>, Vec<usize>), String> {
    if items.is_empty() {
        return Err("el plan está vacío".into());
    }
    if items.len() > MAX_ITEMS {
        return Err(format!(
            "el plan tiene {} issues; como mucho {MAX_ITEMS}: divídelo",
            items.len()
        ));
    }
    let mut errors = Vec::new();
    let keys: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, it)| {
            it.key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| (i + 1).to_string())
        })
        .collect();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (i, key) in keys.iter().enumerate() {
        if key.starts_with('#') || key.chars().count() > MAX_KEY {
            errors.push(format!(
                "issue {}: clave «{key}» no válida (sin «#» y de {MAX_KEY} caracteres como mucho)",
                i + 1
            ));
        }
        if index.insert(key, i).is_some() {
            errors.push(format!("clave repetida: «{key}»"));
        }
    }
    let mut planned = Vec::with_capacity(items.len());
    for (i, it) in items.into_iter().enumerate() {
        let key = keys[i].clone();
        let at = format!("issue «{key}»");
        let title = it.title.trim().to_owned();
        let context = it.context.trim().to_owned();
        let (todo, acceptance) = (it.todo.into_vec(), it.acceptance.into_vec());
        for (missing, what) in [
            (title.is_empty(), "título"),
            (context.is_empty(), "contexto (## Contexto)"),
            (todo.is_empty(), "qué hay que hacer (## Qué hay que hacer)"),
            (
                acceptance.is_empty(),
                "criterios de aceptación (## Criterios de aceptación)",
            ),
        ] {
            if missing {
                errors.push(format!("{at}: falta {what}"));
            }
        }
        let priority = match it.priority.as_deref() {
            None => DEFAULT_PRIORITY,
            Some(p) => parse_priority(p).unwrap_or_else(|| {
                errors.push(format!("{at}: prioridad «{p}» no válida (p0, p1, p2 o p3)"));
                DEFAULT_PRIORITY
            }),
        };
        let (mut depends_on, mut depends_on_existing) = (Vec::new(), Vec::new());
        for dep in &it.depends_on {
            let dep = dep.trim();
            if let Some(n) = dep.strip_prefix('#') {
                match n.parse::<u64>() {
                    Ok(n) if n > 0 => {
                        if !depends_on_existing.contains(&n) {
                            depends_on_existing.push(n);
                        }
                    }
                    _ => errors.push(format!("{at}: dependencia «{dep}» no válida")),
                }
                continue;
            }
            match index.get(dep) {
                Some(&j) if j == i => errors.push(format!("{at}: depende de sí misma")),
                Some(&j) => {
                    if !depends_on.contains(&j) {
                        depends_on.push(j);
                    }
                }
                None => errors.push(format!(
                    "{at}: depende de «{dep}», que no está en el plan (usa su clave, o «#N» \
                     para una issue que ya existe)"
                )),
            }
        }
        planned.push(Planned {
            key,
            title,
            context,
            todo,
            acceptance,
            notes: it
                .notes
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty()),
            depends_on,
            depends_on_existing,
            priority,
            needs_human: it.needs_human,
            labels: it
                .labels
                .into_iter()
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty())
                .collect(),
        });
    }
    if errors.is_empty()
        && let Err(cycle) = topo_order(&planned)
    {
        let keys: Vec<String> = cycle
            .iter()
            .map(|&i| format!("«{}»", planned[i].key))
            .collect();
        errors.push(format!(
            "hay un ciclo de dependencias entre {}",
            keys.join(", ")
        ));
    }
    if !errors.is_empty() {
        return Err(format!(
            "plan no válido, no se ha creado nada:\n- {}",
            errors.join("\n- ")
        ));
    }
    let order = topo_order(&planned).unwrap_or_default();
    Ok((planned, order))
}

/// Orden topológico estable (Kahn eligiendo siempre la primera disponible del plan). Si hay
/// un ciclo, devuelve las issues que no se pueden ordenar.
fn topo_order(items: &[Planned]) -> Result<Vec<usize>, Vec<usize>> {
    let mut pending: Vec<usize> = items.iter().map(|it| it.depends_on.len()).collect();
    let mut done = vec![false; items.len()];
    let mut order = Vec::with_capacity(items.len());
    while let Some(next) = (0..items.len()).find(|&i| !done[i] && pending[i] == 0) {
        done[next] = true;
        order.push(next);
        for (i, it) in items.iter().enumerate() {
            if it.depends_on.contains(&next) {
                pending[i] -= 1;
            }
        }
    }
    if order.len() == items.len() {
        Ok(order)
    } else {
        Err((0..items.len()).filter(|&i| !done[i]).collect())
    }
}

/// Huella corta del plan y su repositorio: liga una confirmación a un plan concreto.
fn fingerprint(repo: &str, items: &[Planned]) -> String {
    let canonical = serde_json::to_string(&(repo, items)).unwrap_or_default();
    let digest = Sha256::digest(canonical.as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

fn plan_mark(fp: &str) -> String {
    format!("(plan {fp})")
}

/// Texto de la pregunta: el plan entero, en orden de creación, y la huella.
fn question_text(bot: &str, repo: &str, items: &[Planned], order: &[usize], fp: &str) -> String {
    // Todo lo escribe el bot: va citado, para que no parezca voz de omaBOT (#1767).
    let cite = |text: &str| {
        let plain = crate::injection::approval_text(text).0;
        format!("«{}»", crate::hub::outflow::inner(&plain))
    };
    let mut text = format!(
        "El bot {} propone crear {} tareas en {}:\n",
        cite(bot),
        items.len(),
        cite(repo)
    );
    for (n, &i) in order.iter().enumerate() {
        let it = &items[i];
        let mut line = format!(
            "\n{}. {} · {}",
            n + 1,
            cite(&it.title),
            it.all_labels()
                .iter()
                .map(|label| cite(label))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let deps: Vec<String> = it
            .depends_on
            .iter()
            .map(|&j| cite(&items[j].title))
            .chain(it.depends_on_existing.iter().map(|n| format!("#{n}")))
            .collect();
        if !deps.is_empty() {
            line.push_str(&format!("\n   Depende de: {}", deps.join(", ")));
        }
        line.push_str(&format!(
            "\n   Criterios: {}",
            it.acceptance
                .iter()
                .map(|text| cite(text))
                .collect::<Vec<_>>()
                .join("; ")
        ));
        text.push_str(&line);
    }
    let mut text: String = if text.chars().count() > MAX_QUESTION {
        let cut: String = text.chars().take(MAX_QUESTION).collect();
        format!("{cut}…")
    } else {
        text
    };
    text.push_str(&format!("\n\n¿Las creo? {}", plan_mark(fp)));
    text
}

/// ¿Confirma la respuesta? Solo un «sí» claro: cualquier otra cosa («sí, pero quita la 3»)
/// no crea nada y vuelve al modelo para que ajuste el plan.
fn is_yes(answer: &str) -> bool {
    let a = answer
        .trim()
        .trim_matches(|c: char| c.is_ascii_punctuation() || matches!(c, '¡' | '¿'))
        .to_lowercase();
    [
        "sí",
        "si",
        "sí, créalas",
        "si, créalas",
        "si, crealas",
        "sí, crealas",
        "créalas",
        "crealas",
        "adelante",
        "vale",
        "ok",
        "de acuerdo",
        "yes",
        "1",
    ]
    .contains(&a.as_str())
}

// ───────────────────────────── Herramienta ─────────────────────────────

/// Una issue creada.
#[derive(Debug, Clone, Serialize)]
struct Created {
    key: String,
    number: u64,
    title: String,
    url: String,
    labels: Vec<String>,
    depends_on: Vec<u64>,
}

fn summary(repo: &str, created: &[Created]) -> String {
    let mut text = format!("Creadas {} issues en {repo}:", created.len());
    for c in created {
        text.push_str(&format!(
            "\n- [#{} {}]({}) · {}",
            c.number,
            c.title,
            c.url,
            c.labels.join(", ")
        ));
        if !c.depends_on.is_empty() {
            let deps: Vec<String> = c.depends_on.iter().map(|n| format!("#{n}")).collect();
            text.push_str(&format!(" · depende de {}", deps.join(", ")));
        }
    }
    text
}

fn not_created(status: &str, text: String, fp: &str, question: Option<QuestionId>) -> ToolOutput {
    ToolOutput::text(text).with_data(json!({
        "status": status,
        "plan": fp,
        "question_id": question,
        "created": [],
    }))
}

/// La confirmación ha caducado: no se crea nada y hay que volver a proponer el plan.
fn expired(fp: &str, id: QuestionId, answer: &str) -> ToolOutput {
    not_created(
        "expired",
        format!(
            "La confirmación del plan ({id}) caducó sin respuesta y se resolvió como «{answer}»: \
             no se ha creado nada. Si el plan sigue haciendo falta, vuelve a proponerlo sin \
             question_id."
        ),
        fp,
        Some(id),
    )
}

fn plan_issues() -> Tool {
    let item_schema = json!({
        "type": "object",
        "properties": {
            "key": {"type": "string", "description": "Clave corta para referirse a esta issue en depends_on (por defecto, su posición: «1», «2»…)."},
            "title": {"type": "string"},
            "context": {"type": "string", "description": "Por qué hace falta (Markdown)."},
            "todo": {
                "description": "Qué hay que hacer: lista de puntos (o texto, uno por línea).",
                "anyOf": [{"type": "array", "items": {"type": "string"}}, {"type": "string"}]
            },
            "acceptance": {
                "description": "Criterios de aceptación comprobables (lista o texto, uno por línea).",
                "anyOf": [{"type": "array", "items": {"type": "string"}}, {"type": "string"}]
            },
            "notes": {"type": "string", "description": "Pistas técnicas (opcional)."},
            "depends_on": {
                "type": "array", "items": {"type": "string"},
                "description": "Claves de otras issues del plan, o «#N» para issues que ya existen."
            },
            "priority": {"type": "string", "enum": ["p0", "p1", "p2", "p3"], "default": "p2"},
            "needs_human": {"type": "boolean", "default": false, "description": "Necesita una decisión humana: «necesita-humano» en vez de «bot-ready»."},
            "labels": {"type": "array", "items": {"type": "string"}, "description": "Otras etiquetas (tipo:, área:…)."}
        },
        "required": ["title", "context", "todo", "acceptance"],
        "additionalProperties": false
    });
    Tool::new(
        "plan_issues",
        "Convierte una petición en un plan de issues y lo crea en la forja. Valida el plan \
         (plantilla completa, prioridades, dependencias sin ciclos), pregunta a la persona con \
         el plan entero (salvo en los repositorios donde ha delegado crearlas) y, si dice que \
         sí, crea las issues en orden (primero las \
         dependencias), escribe «- Depende de #N» con los números reales y las etiqueta \
         (bot-ready o necesita-humano, prio:pN). Devuelve un resumen con enlaces para el chat. \
         Si la confirmación queda pendiente, vuelve a llamarla con el mismo plan y el \
         question_id cuando llegue la respuesta.",
        json!({
            "type": "object",
            "properties": {
                "plan": {"type": "array", "items": item_schema, "minItems": 1, "maxItems": MAX_ITEMS},
                "confirm": {
                    "type": "boolean",
                    "description": "Omítelo: se pregunta salvo en los repositorios donde la persona ha delegado crear issues. true: preguntar siempre. false: crear sin preguntar, solo si el daemon lo permite (OMABOT_PLAN_AUTO_CONFIRM)."
                },
                "question_id": {"type": "string", "description": "Id de una confirmación anterior de este mismo plan que quedó pendiente."},
                "repo": {"type": "string", "description": "propietario/nombre (por defecto, el del complemento)."},
                "plugin": {"type": "string", "description": "Id del complemento de forja si tienes varios."},
                "timeout_s": {
                    "type": "integer", "minimum": 0, "maximum": ASK_MAX_S,
                    "description": format!("Segundos de espera de la confirmación (por defecto {ASK_DEFAULT_S}).")
                }
            },
            "required": ["plan"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: PlanArgs = parse_args(args.clone())?;
            let (items, order) = validate(a.plan)?;
            let (forge, plugin) = ctx
                .hub
                .forge_for(&ctx.bot, a.plugin.as_deref())
                .await
                .map_err(|(_, m)| m)?;
            let repo = repo_for(a.repo, &plugin)?;
            ctx.hub
                .check_outflow_with_plugin(&ctx.bot, "plan_issues", &args, ctx.round, Some(&plugin))
                .await?;
            ctx.hub
                .check_forge_destination(&ctx.bot, a.plugin.as_deref(), &plugin)?;
            let repo_name = repo.to_string();
            let fp = fingerprint(&repo_name, &items);
            let config = PlanConfig::from_env();

            // Confirmación.
            let question = match a.question_id {
                Some(id) => {
                    let q = ctx
                        .hub
                        .question(id)
                        .map_err(|(_, m)| m)?
                        .filter(|q| q.bot_id == ctx.bot.id)
                        .ok_or_else(|| format!("no tienes ninguna pregunta {id}"))?;
                    if !q.question.contains(&plan_mark(&fp)) {
                        return Err(format!(
                            "la pregunta {id} era de otro plan (o de otro repositorio): llama \
                             sin question_id para preguntar por este"
                        ));
                    }
                    match (q.state, q.answer) {
                        (QuestionState::Answered, Some(answer)) => Some((id, answer)),
                        (QuestionState::Expired, answer) => {
                            return Ok(expired(&fp, id, answer.as_deref().unwrap_or(NO)));
                        }
                        _ => {
                            return Ok(not_created(
                                "pending",
                                format!(
                                    "La pregunta {id} sigue sin respuesta: no se ha creado nada."
                                ),
                                &fp,
                                Some(id),
                            ));
                        }
                    }
                }
                // Sin saber quién lanzó el turno no vale la delegación (#1665).
                None if config.skips_in_turn(
                    &repo_name,
                    a.confirm,
                    &ctx.hub.turn_info(ctx.bot.id),
                ) =>
                {
                    None
                }
                None => {
                    let secs = a.timeout_s.unwrap_or(ASK_DEFAULT_S).min(ASK_MAX_S);
                    let text = question_text(&ctx.bot.name, &repo_name, &items, &order, &fp);
                    // Sin `approval`: un plan nunca admite «permitir para esta sesión», cada
                    // plan se confirma. Si caduca, «No».
                    let (q, outcome) = ctx
                        .hub
                        .ask_human(
                            &ctx.bot,
                            text,
                            vec![YES.into(), NO.into()],
                            Urgency::Normal,
                            Duration::from_secs(secs),
                            AskOptions {
                                on_expiry: Some(NO.into()),
                                ..AskOptions::default()
                            },
                        )
                        .await
                        .map_err(|(_, m)| m)?;
                    match outcome {
                        AskOutcome::Answered(answer) => Some((q.id, answer)),
                        // Nunca llega: sin `approval` no hay concesión que valga.
                        AskOutcome::Granted { .. } => {
                            return Err("un plan no se aprueba con una concesión".into());
                        }
                        AskOutcome::Expired(answer) => {
                            return Ok(expired(&fp, q.id, &answer));
                        }
                        AskOutcome::Pending => {
                            return Ok(not_created(
                                "pending",
                                format!(
                                    "Sin respuesta tras {secs} s: no se ha creado nada. La \
                                     pregunta {} sigue pendiente; cuando te llegue la respuesta, \
                                     vuelve a llamar a plan_issues con el mismo plan y \
                                     question_id «{}».",
                                    q.id, q.id
                                ),
                                &fp,
                                Some(q.id),
                            ));
                        }
                    }
                }
            };
            if let Some((id, answer)) = &question
                && !is_yes(answer)
            {
                return Ok(not_created(
                    "declined",
                    format!(
                        "La persona no ha confirmado el plan («{answer}»): no se ha creado nada. \
                         Si pide cambios, ajusta el plan y vuelve a proponerlo."
                    ),
                    &fp,
                    Some(*id),
                ));
            }

            // Creación, en orden topológico.
            let mut numbers: HashMap<usize, u64> = HashMap::new();
            let mut created: Vec<Created> = Vec::new();
            let mut warnings: Vec<String> = Vec::new();
            for &i in &order {
                let it = &items[i];
                let mut deps: Vec<u64> = it
                    .depends_on
                    .iter()
                    .filter_map(|j| numbers.get(j).copied())
                    .collect();
                deps.extend(it.depends_on_existing.iter().copied());
                let body = issue_body(
                    &it.context,
                    &it.todo,
                    &it.acceptance,
                    it.notes.as_deref(),
                    &deps,
                    &ctx.bot.name,
                );
                let labels = it.all_labels();
                match create_labeled_issue(forge.as_ref(), &repo, &it.title, &body, labels.clone())
                    .await
                {
                    Ok((issue, warning)) => {
                        tracing::info!(bot = %ctx.bot.id, %repo, number = issue.number, "issue del plan creada");
                        if let Some(w) = warning {
                            warnings.push(format!("#{}: {w}", issue.number));
                        }
                        numbers.insert(i, issue.number);
                        created.push(Created {
                            key: it.key.clone(),
                            number: issue.number,
                            title: issue.title,
                            url: issue.url,
                            labels: if issue.labels.is_empty() {
                                labels
                            } else {
                                issue.labels
                            },
                            depends_on: deps,
                        });
                    }
                    Err(e) => {
                        let done = if created.is_empty() {
                            "No se ha creado ninguna.".to_owned()
                        } else {
                            summary(&repo_name, &created)
                        };
                        return Err(format!(
                            "Error al crear «{}»: {e}. Se ha parado ahí. {done}",
                            it.title
                        ));
                    }
                }
            }
            let mut text = summary(&repo_name, &created);
            if !warnings.is_empty() {
                text.push_str(&format!("\n\nAvisos: {}", warnings.join("; ")));
            }
            Ok(ToolOutput::text(text).with_data(json!({
                "status": "created",
                "plan": fp,
                "question_id": question.map(|(id, _)| id),
                "repo": repo,
                "plugin_id": plugin.id,
                "created": created,
                "warnings": warnings,
            })))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct FakeIssueForge {
        issue: Mutex<omabot_forge::Issue>,
        reads: Mutex<VecDeque<omabot_forge::Issue>>,
        fail_labels: bool,
        change_before_body: bool,
        writes: Mutex<Vec<&'static str>>,
    }

    impl FakeIssueForge {
        fn new(issue: omabot_forge::Issue) -> Self {
            Self {
                issue: Mutex::new(issue),
                reads: Mutex::new(VecDeque::new()),
                fail_labels: false,
                change_before_body: false,
                writes: Mutex::new(Vec::new()),
            }
        }

        fn with_reads(mut self, reads: Vec<omabot_forge::Issue>) -> Self {
            self.reads = Mutex::new(reads.into());
            self
        }

        fn failing_labels(mut self) -> Self {
            self.fail_labels = true;
            self
        }

        fn changing_before_body(mut self) -> Self {
            self.change_before_body = true;
            self
        }
    }

    #[async_trait::async_trait]
    impl IssueUpdateForge for FakeIssueForge {
        async fn get(
            &self,
            _: &omabot_forge::RepoRef,
            _: u64,
        ) -> omabot_forge::Result<omabot_forge::Issue> {
            if let Some(issue) = self.reads.lock().unwrap().pop_front() {
                return Ok(issue);
            }
            Ok(self.issue.lock().unwrap().clone())
        }

        async fn update_body_if_version(
            &self,
            _: &omabot_forge::RepoRef,
            _: u64,
            body: &str,
            content_version: i64,
        ) -> omabot_forge::Result<()> {
            self.writes.lock().unwrap().push("body");
            let mut issue = self.issue.lock().unwrap();
            if self.change_before_body {
                issue.body = Some("edición concurrente".into());
                issue.content_version = Some(content_version + 1);
            }
            if issue.content_version != Some(content_version) {
                return Err(omabot_forge::ForgeError::Conflict(
                    "versión de contenido obsoleta".into(),
                ));
            }
            issue.body = Some(body.to_owned());
            issue.content_version = Some(content_version + 1);
            Ok(())
        }

        async fn update_body(
            &self,
            _: &omabot_forge::RepoRef,
            _: u64,
            body: &str,
        ) -> omabot_forge::Result<()> {
            self.writes.lock().unwrap().push("body");
            self.issue.lock().unwrap().body = Some(body.to_owned());
            Ok(())
        }

        async fn add_labels(
            &self,
            _: &omabot_forge::RepoRef,
            _: u64,
            labels: &[String],
        ) -> omabot_forge::Result<()> {
            self.writes.lock().unwrap().push("labels");
            if self.fail_labels {
                return Err(omabot_forge::ForgeError::Api {
                    status: 503,
                    message: "fallo simulado".into(),
                });
            }
            let mut issue = self.issue.lock().unwrap();
            for label in labels {
                if !issue
                    .labels
                    .iter()
                    .any(|old| old.eq_ignore_ascii_case(label))
                {
                    issue.labels.push(label.clone());
                }
            }
            Ok(())
        }
    }

    fn test_repo() -> omabot_forge::RepoRef {
        "equipo/proyecto".parse().unwrap()
    }

    fn existing_issue(body: &str, labels: &[&str], revision: &str) -> omabot_forge::Issue {
        omabot_forge::Issue {
            number: 7,
            revision: Some(revision.into()),
            content_version: Some(1),
            title: "Issue incompleta".into(),
            body: Some(body.into()),
            state: omabot_forge::ResourceState::Open,
            author: None,
            assignees: vec![],
            labels: labels.iter().map(|label| (*label).into()).collect(),
            url: "https://forja.example/equipo/proyecto/issues/7".into(),
        }
    }

    #[test]
    fn issue_update_proposal_preserves_source_and_is_idempotent() {
        let body = "## Contexto\nTexto original\n- [x] ya hecho\n\nDepende de #44\n\n<!-- omabot-backlog-key: co-planner -->\n";
        let merged = merge_planner_body(body, "## Criterios\n- [ ] comprobar");
        assert!(merged.starts_with(body), "{merged}");
        assert!(merged.contains("#44") && merged.contains("- [x] ya hecho"));
        assert!(merged.contains("<!-- omabot-backlog-key: co-planner -->"));
        assert_eq!(
            merge_planner_body(&merged, "## Criterios\n- [ ] comprobar"),
            merged
        );

        let issue = existing_issue(&merged, &["area:api", "necesita-humano"], "v1");
        assert_eq!(
            safe_add_labels(&issue, vec!["bot-ready".into(), "prio:p2".into()]),
            ["prio:p2"]
        );
        assert_eq!(
            safe_add_labels(&issue, vec!["necesita-humano".into()]),
            Vec::<String>::new()
        );
        assert_eq!(
            safe_add_labels(&issue, vec!["en-curso".into()]),
            Vec::<String>::new()
        );
    }

    #[tokio::test]
    async fn fake_forge_stops_on_revision_conflict_or_in_course() {
        let original = existing_issue("cuerpo", &["area:api"], "v1");
        let concurrent = existing_issue("cuerpo", &["area:api"], "v2");
        let forge =
            FakeIssueForge::new(original.clone()).with_reads(vec![original.clone(), concurrent]);
        let error = update_issue_safely(
            &forge,
            &test_repo(),
            7,
            "criterios",
            vec!["bot-ready".into()],
            true,
        )
        .await
        .unwrap_err();
        assert!(error.contains("Conflicto"), "{error}");
        assert!(forge.writes.lock().unwrap().is_empty());

        let in_course = existing_issue("cuerpo", &["area:api", "en-curso"], "v2");
        let forge = FakeIssueForge::new(original.clone()).with_reads(vec![original, in_course]);
        let error = update_issue_safely(
            &forge,
            &test_repo(),
            7,
            "criterios",
            vec!["bot-ready".into()],
            true,
        )
        .await
        .unwrap_err();
        assert!(error.contains("en-curso"), "{error}");
        assert!(forge.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn fake_forge_rejects_proposed_in_course_without_writes() {
        let forge = FakeIssueForge::new(existing_issue("cuerpo", &["area:api"], "v1"));
        let error = update_issue_safely(
            &forge,
            &test_repo(),
            7,
            "criterios",
            vec!["en-curso".into()],
            true,
        )
        .await
        .unwrap_err();
        assert!(error.contains("la gestiona el flujo"), "{error}");
        assert!(forge.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn fake_forge_conditional_patch_preserves_edit_at_write_time() {
        let original = existing_issue("cuerpo original", &["area:api"], "v1");
        let forge = FakeIssueForge::new(original.clone()).changing_before_body();
        let error = update_issue_safely(
            &forge,
            &test_repo(),
            7,
            "criterios",
            vec!["bot-ready".into()],
            true,
        )
        .await
        .unwrap_err();
        assert!(error.contains("no se pudo actualizar el cuerpo"), "{error}");
        assert_eq!(
            forge.issue.lock().unwrap().body.as_deref(),
            Some("edición concurrente")
        );
        assert_eq!(*forge.writes.lock().unwrap(), ["body"]);
    }

    #[tokio::test]
    async fn github_rechecks_before_write_and_reports_race_after_write() {
        let mut original = existing_issue("cuerpo", &["area:api"], "v1");
        original.content_version = None;
        let mut changed = original.clone();
        changed.body = Some("edición ajena".into());
        changed.revision = Some("v2".into());
        let forge = FakeIssueForge::new(original.clone()).with_reads(vec![
            original.clone(),
            original.clone(),
            original.clone(),
            changed,
        ]);
        let output = update_issue_safely(&forge, &test_repo(), 7, "criterios", vec![], true)
            .await
            .unwrap();
        assert_eq!(
            output.data.as_ref().unwrap()["status"],
            "possible_concurrent_edit"
        );
        assert!(output.text.contains("edición ajena"));
        assert_eq!(*forge.writes.lock().unwrap(), ["body"]);

        let mut changed_before_write = original.clone();
        changed_before_write.revision = Some("v2".into());
        let forge = FakeIssueForge::new(original.clone()).with_reads(vec![
            original.clone(),
            original,
            changed_before_write,
        ]);
        let error = update_issue_safely(&forge, &test_repo(), 7, "criterios", vec![], true)
            .await
            .unwrap_err();
        assert!(error.contains("antes de escribir el cuerpo"));
        assert!(forge.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn detects_foreign_header_changes_after_body_patch() {
        let mut original = existing_issue("cuerpo", &["area:api"], "v1");
        original.content_version = None;
        let mut changed_title = original.clone();
        changed_title.title = "Título editado por otra persona".into();
        let mut changed_state = original.clone();
        changed_state.state = omabot_forge::ResourceState::Closed;
        let mut changed_labels = original.clone();
        changed_labels.labels.push("prioridad-alta".into());

        for mut changed_after_write in [changed_title, changed_state, changed_labels] {
            changed_after_write.body = Some(merge_planner_body("cuerpo", "criterios"));
            let forge = FakeIssueForge::new(original.clone()).with_reads(vec![
                original.clone(),
                original.clone(),
                original.clone(),
                changed_after_write,
            ]);

            let output = update_issue_safely(&forge, &test_repo(), 7, "criterios", vec![], true)
                .await
                .unwrap();

            assert_eq!(
                output.data.as_ref().unwrap()["status"],
                "possible_concurrent_edit"
            );
            assert!(output.text.contains("posible edición ajena"));
        }
    }

    #[tokio::test]
    async fn fake_forge_revalidates_before_each_write() {
        let original = existing_issue("cuerpo", &["area:api"], "v1");
        let latest = existing_issue("cuerpo", &["area:api"], "v1");
        let mut changed = existing_issue("cuerpo editado", &["area:api"], "v2");
        changed.labels.push("necesita-humano".into());
        let forge = FakeIssueForge::new(original.clone()).with_reads(vec![
            original.clone(),
            latest,
            changed,
        ]);
        let error = update_issue_safely(
            &forge,
            &test_repo(),
            7,
            "criterios",
            vec!["bot-ready".into()],
            true,
        )
        .await
        .unwrap_err();
        assert!(error.contains("antes de escribir el cuerpo"), "{error}");
        assert!(forge.writes.lock().unwrap().is_empty());

        let mut decision = existing_issue("contexto", &["area:api"], "v2");
        decision.labels.push("necesita-humano".into());
        let forge = FakeIssueForge::new(original.clone()).with_reads(vec![
            original.clone(),
            original.clone(),
            original,
            {
                let mut after_body = existing_issue("cuerpo", &["area:api"], "v1");
                after_body.body = Some(merge_planner_body("cuerpo", "criterios"));
                after_body
            },
            {
                decision.body = Some(merge_planner_body("cuerpo", "criterios"));
                decision
            },
        ]);
        let error = update_issue_safely(
            &forge,
            &test_repo(),
            7,
            "criterios",
            vec!["prio:p2".into()],
            true,
        )
        .await
        .unwrap_err();
        assert!(error.contains("antes de añadir etiquetas"), "{error}");
        assert_eq!(*forge.writes.lock().unwrap(), ["body"]);
    }

    #[tokio::test]
    async fn fake_forge_reports_partial_label_failure_and_preserves_foreign_labels() {
        let original = existing_issue(
            "texto origen\n- [x] terminado\nDepende de #44",
            &["area:ajena"],
            "v1",
        );
        let forge = FakeIssueForge::new(original).failing_labels();
        let result = update_issue_safely(
            &forge,
            &test_repo(),
            7,
            "## Criterios\n- [ ] listo",
            vec!["prio:p2".into()],
            true,
        )
        .await
        .unwrap();
        assert_eq!(result.data.as_ref().unwrap()["status"], "partial");
        assert!(
            result.text.contains("Actualización parcial")
                && result.text.contains("Verifica antes de reintentar")
        );
        let saved = forge.issue.lock().unwrap();
        assert!(saved.body.as_deref().unwrap().contains("Depende de #44"));
        assert!(saved.body.as_deref().unwrap().contains("- [x] terminado"));
        assert_eq!(saved.labels, ["area:ajena"]);
        assert_eq!(*forge.writes.lock().unwrap(), ["body", "labels"]);
    }

    #[tokio::test]
    async fn fake_forge_never_updates_issue_with_human_decision() {
        let original = existing_issue("contexto", &["necesita-humano", "tipo:api"], "v1");
        let forge = FakeIssueForge::new(original.clone());
        let proposal = "## Criterios\n- [ ] validar";
        let proposed = update_issue_safely(
            &forge,
            &test_repo(),
            7,
            proposal,
            vec!["bot-ready".into()],
            true,
        )
        .await
        .unwrap_err();
        assert!(proposed.contains("necesita-humano"));
        assert!(forge.writes.lock().unwrap().is_empty());
        let saved = forge.issue.lock().unwrap();
        assert_eq!(saved.body.as_deref(), Some("contexto"));
        assert!(saved.has_label("necesita-humano"));
        assert!(!saved.has_label("bot-ready"));
        assert!(issue_revision_equal(
            &original,
            &existing_issue("contexto", &["necesita-humano", "tipo:api"], "v1")
        ));
    }

    fn item(key: &str, deps: &[&str]) -> ItemArgs {
        ItemArgs {
            key: Some(key.into()),
            title: format!("Issue {key}"),
            context: "Hace falta.".into(),
            todo: Items::Many(vec!["Hacerlo".into()]),
            acceptance: Items::One("Test".into()),
            notes: None,
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
            priority: None,
            needs_human: false,
            labels: vec![],
        }
    }

    #[test]
    fn delegated_repositories_skip_the_question_and_others_do_not() {
        let person = Some(TurnOrigin::Person);
        let c = PlanConfig::parse("equipo/app, Equipo/Web");
        assert!(c.skips_question("Equipo/App", None, person));
        assert!(c.skips_question("equipo/web", Some(false), Some(TurnOrigin::System)));
        assert!(!c.skips_question("equipo/otro", None, person));
        assert!(!c.skips_question("equipo/otro", Some(false), person));
        assert!(!c.skips_question("equipo/app", Some(true), person));
        for origin in [TurnOrigin::Api, TurnOrigin::Routine, TurnOrigin::Event] {
            assert!(!c.skips_question("equipo/app", None, Some(origin)));
        }
        // En un turno del que no se sabe quién lo lanzó no vale la delegación (#1665).
        let mut info = crate::hub::origin::TurnInfo {
            origin: person,
            ..Default::default()
        };
        assert!(c.skips_in_turn("equipo/app", None, &info));
        info.unknown = true;
        assert!(!c.skips_in_turn("equipo/app", None, &info));
        assert!(!c.skips_in_turn("equipo/app", Some(false), &info));
        // El modo anterior sigue pidiendo que el modelo lo diga.
        let c = PlanConfig::parse("1");
        assert!(c.skips_question("equipo/app", Some(false), person));
        assert!(!c.skips_question("equipo/app", None, person));
        assert!(!PlanConfig::parse("").skips_question("equipo/app", Some(false), person));
    }

    #[test]
    fn orders_dependencies_first_and_keeps_plan_order_otherwise() {
        let (items, order) = validate(vec![
            item("ui", &["api", "#12"]),
            item("api", &["db"]),
            item("docs", &[]),
            item("db", &[]),
        ])
        .unwrap();
        let keys: Vec<&str> = order.iter().map(|&i| items[i].key.as_str()).collect();
        assert_eq!(keys, ["docs", "db", "api", "ui"]);
        assert_eq!(items[0].depends_on, [1]);
        assert_eq!(items[0].depends_on_existing, [12]);
    }

    #[test]
    fn rejects_cycles_unknown_deps_and_incomplete_templates() {
        let e = validate(vec![
            item("a", &["b"]),
            item("b", &["c"]),
            item("c", &["a"]),
        ])
        .unwrap_err();
        assert!(
            e.contains("ciclo") && e.contains("«a»") && e.contains("«c»"),
            "{e}"
        );
        let e = validate(vec![item("a", &["a"])]).unwrap_err();
        assert!(e.contains("sí misma"), "{e}");
        let e = validate(vec![item("a", &["zeta", "#0"])]).unwrap_err();
        assert!(e.contains("«zeta»") && e.contains("«#0»"), "{e}");
        let e = validate(vec![item("a", &[]), item("a", &[])]).unwrap_err();
        assert!(e.contains("repetida"), "{e}");
        let mut bad = item("a", &[]);
        bad.context = " ".into();
        bad.acceptance = Items::Many(vec![]);
        bad.priority = Some("urgente".into());
        let e = validate(vec![bad]).unwrap_err();
        for part in ["## Contexto", "## Criterios de aceptación", "«urgente»"] {
            assert!(e.contains(part), "falta {part}: {e}");
        }
        assert!(validate(vec![]).is_err());
        // Sin clave: la posición.
        let mut first = item("x", &[]);
        first.key = None;
        let (items, _) = validate(vec![first, item("y", &["1"])]).unwrap();
        assert_eq!(
            (items[0].key.as_str(), items[1].depends_on.as_slice()),
            ("1", &[0][..])
        );
    }

    #[test]
    fn labels_status_priority_and_extras() {
        let mut it = item("a", &[]);
        it.priority = Some("prio:P1".into());
        it.labels = vec!["tipo:feature".into(), "bot-ready".into(), "prio:p0".into()];
        let (items, _) = validate(vec![it]).unwrap();
        assert_eq!(
            items[0].all_labels(),
            ["bot-ready", "prio:p1", "tipo:feature"]
        );
        let mut it = item("b", &[]);
        it.needs_human = true;
        let (items, _) = validate(vec![it]).unwrap();
        assert_eq!(items[0].all_labels(), ["necesita-humano", "prio:p2"]);
    }

    #[test]
    fn only_a_clear_yes_confirms() {
        for y in [YES, "sí", "Si.", "¡Adelante!", "ok", "1", " vale "] {
            assert!(is_yes(y), "{y}");
        }
        for n in [NO, "Sí, pero quita la 3", "mejor mañana", "", "2"] {
            assert!(!is_yes(n), "{n}");
        }
    }

    #[test]
    fn question_lists_the_plan_and_its_fingerprint() {
        let (items, order) = validate(vec![item("ui", &["db"]), item("db", &[])]).unwrap();
        let fp = fingerprint("equipo/proyecto", &items);
        assert_eq!(fp.len(), 8);
        assert_ne!(fp, fingerprint("otro/repo", &items));
        let q = question_text("Coordi", "equipo/proyecto", &items, &order, &fp);
        let (db, ui) = (q.find("1. «Issue db»"), q.find("2. «Issue ui»"));
        assert!(db.is_some() && ui.is_some(), "{q}");
        assert!(q.contains("Depende de: «Issue db»"), "{q}");
        assert!(q.ends_with(&plan_mark(&fp)), "{q}");
    }
}
