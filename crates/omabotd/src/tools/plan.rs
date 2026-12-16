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
use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};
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
    vec![plan_issues()]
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
    let mut text = format!("{bot} propone crear {} issues en {repo}:\n", items.len());
    for (n, &i) in order.iter().enumerate() {
        let it = &items[i];
        let mut line = format!(
            "\n{}. «{}» · {}",
            n + 1,
            it.title,
            it.all_labels().join(", ")
        );
        let deps: Vec<String> = it
            .depends_on
            .iter()
            .map(|&j| format!("«{}»", items[j].title))
            .chain(it.depends_on_existing.iter().map(|n| format!("#{n}")))
            .collect();
        if !deps.is_empty() {
            line.push_str(&format!("\n   Depende de: {}", deps.join(", ")));
        }
        line.push_str(&format!("\n   Criterios: {}", it.acceptance.join("; ")));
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
            let a: PlanArgs = parse_args(args)?;
            let (items, order) = validate(a.plan)?;
            let (forge, plugin) = ctx
                .hub
                .forge_for(&ctx.bot, a.plugin.as_deref())
                .await
                .map_err(|(_, m)| m)?;
            let repo = repo_for(a.repo, &plugin)?;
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
                None if config.skips_question(
                    &repo_name,
                    a.confirm,
                    ctx.hub.turn_info(ctx.bot.id).origin,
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
