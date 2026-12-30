//! Permisos de las herramientas MCP de la persona en los bots con `codex` (exec) (#1768).
//!
//! `codex exec` no puede preguntar durante el turno, así que no tiene puente: nunca crea
//! tarjetas de permiso del motor. Las que veía la persona las pedía el propio bot, con
//! `ask_human` (una aprobación que solo consulta esa misma herramienta) o con una propuesta de
//! `bot_update`. Se aceptaban y no llegaban a Codex.
//!
//! - **Al lanzar**, una regla `allow` con el nombre exacto de una herramienta (sin comodines ni
//!   alcance) se le pasa a Codex solo para esa herramienta, si Codex confirma que existe, que no
//!   declara que escribe y que esa versión lo admite. Solo en turnos de la persona sin
//!   contaminar. Quitar la regla la retira en el siguiente lanzamiento.
//! - **Si la herramienta no aclara si solo consulta**, la regla solo vale si la persona la aceptó
//!   después de leerlo ([`PermissionRule::accepts_undeclared`]). Las que ya existían, no.
//! - **Tras un bloqueo**, la persona recibe un aviso que dice quién lo ha bloqueado y qué hacer.
//!   Si basta con su permiso, se le deja la propuesta. No se repite hasta que cambien las
//!   reglas, el motor o su versión.
//! - **`ask_human` y `bot_update`** no piden un permiso que no serviría.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use omabot_engines::{ENGINE_CODEX, Engine, McpCheck, McpOffer, McpRefusal, McpToolRef, Turn};
use omabot_proto::permissions::{Effect, Target};
use omabot_proto::{Approval, Bot, BotId, Channel, PermissionRule, TurnOrigin};

use super::botversions::BotPatch;
use super::permissions::forbidden_reason;
use super::{Hub, TurnId, lock};

/// Prefijo de los avisos ya dados, en los ajustes del daemon.
const NOTICE_PREFIX: &str = "codex_mcp.aviso.";
/// Herramientas bloqueadas que se recuerdan por bot.
const MAX_BLOCKED: usize = 64;
/// Bloqueos que se explican como mucho en un turno.
pub(super) const MAX_EXPLAINED: usize = 4;

/// Lo que Codex ha bloqueado a cada bot desde que arrancó el daemon.
pub(super) type Blocked = Mutex<HashMap<BotId, HashSet<McpToolRef>>>;

/// Con qué permisos MCP sale un turno de `codex` exec.
#[derive(Debug, Default)]
pub(super) struct Launch {
    /// Lo pide la persona, está delante y el turno no trae nada leído de fuera.
    pub clean_person: bool,
    pub grants: Vec<McpToolRef>,
}

/// Qué dicen las reglas de una herramienta MCP entera, valga para los argumentos que valga.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stance {
    /// Un `allow` con su nombre exacto y nada que lo recorte.
    Allowed,
    /// Una regla la deniega, la pregunta o la manda revisar (y es esta).
    Restricted(String),
    /// Solo un `allow` con comodines o con alcance.
    Partial,
    None,
}

/// `mcp__…` de un servidor que no es el de omaBOT.
fn external(tool: &str) -> bool {
    let tool = tool.to_ascii_lowercase();
    tool.starts_with("mcp__") && !crate::timeline::is_omabot_tool(&tool, "")
}

/// ¿Es el `allow` exacto que se puede llevar a Codex? El alcance no: al lanzar no se conocen los
/// argumentos.
fn exact_allow(rule: &PermissionRule) -> bool {
    rule.effect == Effect::Allow
        && rule.scope.is_empty()
        && external(&rule.tool)
        && McpToolRef::parse(&rule.tool).is_some()
        && forbidden_reason(&rule.tool, "").is_none()
}

/// ¿Toca `rule` a `tool` con algunos argumentos?
fn touches(rule: &PermissionRule, tool: &str) -> bool {
    let any = PermissionRule {
        scope: String::new(),
        ..rule.clone()
    };
    any.matches(tool, &Target::None)
}

fn stance(rules: &[PermissionRule], tool: &str) -> Stance {
    let mine = || {
        rules
            .iter()
            .filter(|r| r.applies_to(Some(TurnOrigin::Person)) && touches(r, tool))
    };
    if let Some(r) = mine().find(|r| r.effect != Effect::Allow) {
        return Stance::Restricted(r.describe());
    }
    if mine().any(|r| exact_allow(r) && r.tool.eq_ignore_ascii_case(tool)) {
        return Stance::Allowed;
    }
    match mine().next() {
        Some(_) => Stance::Partial,
        None => Stance::None,
    }
}

/// Herramientas que las reglas permiten del todo en un turno de la persona.
fn candidates(rules: &[PermissionRule]) -> Vec<String> {
    let mut seen = HashSet::new();
    rules
        .iter()
        .filter(|r| exact_allow(r) && stance(rules, &r.tool) == Stance::Allowed)
        .filter(|r| seen.insert(r.tool.to_ascii_lowercase()))
        .map(|r| r.tool.clone())
        .collect()
}

/// ¿Aceptó la persona usar `tool` sabiendo que no aclara si solo consulta?
fn accepted_undeclared(rules: &[PermissionRule], tool: &str) -> bool {
    rules.iter().any(|r| {
        exact_allow(r)
            && r.accepts_undeclared()
            && r.applies_to(Some(TurnOrigin::Person))
            && r.tool.eq_ignore_ascii_case(tool)
    })
}

/// ¿Basta con las reglas que hay para llevar `offer` a Codex?
fn covered(rules: &[PermissionRule], offer: &McpOffer) -> bool {
    let name = offer.tool.rule_name();
    stance(rules, &name) == Stance::Allowed
        && (offer.declares_read_only || accepted_undeclared(rules, &name))
}

/// Lo que la persona tiene que leer antes de aceptar una herramienta que no aclara qué hace.
fn undeclared_warning(tool: &McpToolRef, bot: &str) -> String {
    format!(
        "«{}» de «{}» no aclara si solo consulta: también podría cambiar datos. Si la permites, \
         {} podrá usarla sin preguntarte cada vez.",
        short(tool.tool()),
        short(tool.server()),
        short(bot)
    )
}

/// Otros servidores que la persona ya ha permitido, además del de `tool`.
fn other_servers(rules: &[PermissionRule], tool: &McpToolRef) -> Vec<String> {
    let names: BTreeSet<String> = rules
        .iter()
        .filter(|r| r.effect == Effect::Allow && external(&r.tool))
        .filter_map(|r| super::outflow::mcp_server(&r.tool).map(str::to_ascii_lowercase))
        .filter(|s| !s.eq_ignore_ascii_case(tool.server()))
        .collect();
    names.into_iter().collect()
}

/// Aviso de que dos servidores permitidos pueden pasarse datos. Vacío si no hay otro.
fn combined(rules: &[PermissionRule], tool: &McpToolRef) -> String {
    let others = other_servers(rules, tool);
    if others.is_empty() {
        return String::new();
    }
    let more = if others.len() > 1 { " y otros" } else { "" };
    let first: String = short(&others[0]);
    format!(
        " Ojo: ya tiene permitido «{first}»{more}. Lo que lea en un sitio podría acabar en una \
         consulta al otro sin que omaBOT lo vea."
    )
}

const UNCHECKED: &str = "omaBOT no ha podido comprobar con Codex si se puede permitir. Revisa que \
                         Codex funciona y vuelve a pedirlo.";

const USE_APP_SERVER: &str = "Para usarla, cambia el motor del bot a «Codex (app-server)» en su \
                              ficha: ese sí te pregunta en cada caso.";

/// Por qué no se puede permitir `tool`, con el remedio, para la persona.
fn refusal_text(why: &McpRefusal, server: &str) -> String {
    match why {
        McpRefusal::Name => {
            "omaBOT no puede identificar esa herramienta sin confundirla con otra, así que no la \
             permite por adelantado."
                .into()
        }
        McpRefusal::NoServer => format!(
            "Codex no tiene activo ningún servidor «{server}» en la configuración que usa este \
             bot. Añádelo o actívalo en Codex. Si el bot tiene configuración propia, tiene que \
             estar en ella."
        ),
        McpRefusal::ServerDown => format!(
            "El servidor «{server}» no ha respondido a Codex. Comprueba que arranca y que su \
             sesión sigue abierta."
        ),
        McpRefusal::NoTool => format!(
            "El servidor «{server}» ya no ofrece esa herramienta. Revisa el nombre o la versión \
             del servidor."
        ),
        McpRefusal::Writes => format!(
            "El servidor declara que esta herramienta puede cambiar cosas, y con este motor no \
             hay forma de preguntarte antes de cada uso. {USE_APP_SERVER}"
        ),
        McpRefusal::Unsupported(version) => format!(
            "La versión de Codex instalada{} no permite autorizar una sola herramienta. \
             Actualiza Codex (0.177.1 o posterior) y vuelve a intentarlo.",
            version
                .as_deref()
                .map(|v| format!(" ({v})"))
                .unwrap_or_default()
        ),
    }
}

/// Nombre corto del caso, para no repetir el mismo aviso.
fn refusal_kind(why: &McpRefusal) -> &'static str {
    match why {
        McpRefusal::Name => "nombre",
        McpRefusal::NoServer => "sin_servidor",
        McpRefusal::ServerDown => "servidor_caido",
        McpRefusal::NoTool => "sin_herramienta",
        McpRefusal::Writes => "escribe",
        McpRefusal::Unsupported(_) => "version",
    }
}

/// ¿Aparece `word` en `text` como palabra suelta? Los dos, en minúsculas.
fn has_word(text: &str, word: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    text.match_indices(word).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(part)
            && !text[i + word.len()..]
                .trim_start_matches('.')
                .chars()
                .next()
                .is_some_and(part)
    })
}

impl Hub {
    fn uses_codex_exec(&self, bot: &Bot) -> bool {
        self.resolve_engine(&bot.engine) == ENGINE_CODEX
    }

    /// Permisos MCP con los que sale este turno. Pregunta a Codex solo si alguna regla puede
    /// valer. Ante cualquier fallo, ninguno: Codex la bloqueará y se explicará entonces.
    pub(super) async fn codex_mcp_launch(
        &self,
        bot: &Bot,
        channel: &Channel,
        engine: &dyn Engine,
        turn: &Turn,
        reply_id: TurnId,
        attended: bool,
    ) -> Launch {
        let clean = || {
            attended
                && !turn.read_only
                && self.clean_person_turn(reply_id)
                && !self.born_outside(reply_id)
        };
        if engine.name() != ENGINE_CODEX || !clean() {
            return Launch::default();
        }
        let wanted = candidates(&self.rules_or_none(bot.id));
        if wanted.is_empty() {
            return Launch {
                clean_person: true,
                grants: Vec::new(),
            };
        }
        let checked = match engine.check_mcp_tools(turn, &wanted, false) {
            Some(check) => check.await,
            None => return Launch::default(),
        };
        // La persona puede haber cambiado las reglas mientras Codex respondía.
        let rules = self.rules_or_none(bot.id);
        let version = checked.as_ref().ok().and_then(|c| c.version.clone());
        let mut grants = Vec::new();
        let mut lost = Vec::new();
        match checked {
            Ok(check) => {
                for (name, tool) in wanted.iter().zip(check.tools) {
                    match tool {
                        Ok(offer) if covered(&rules, &offer) => grants.push(offer.tool),
                        // Si le hace falta, Codex la bloqueará y se explicará entonces.
                        Ok(_) => {}
                        Err(why @ (McpRefusal::ServerDown | McpRefusal::Writes)) => {
                            lost.push((name, refusal_kind(&why), Some(why)));
                        }
                        Err(_) => {}
                    }
                }
            }
            Err(why) => {
                tracing::warn!(bot = %bot.id, "no se pudieron comprobar sus herramientas MCP: {why}");
                lost.extend(wanted.iter().map(|name| (name, "sin_comprobar", None)));
            }
        }
        // El mensaje sale igual, sin esos permisos.
        for (name, kind, why) in lost.into_iter().take(MAX_EXPLAINED) {
            let Some(tool) = McpToolRef::parse(name) else {
                continue;
            };
            if !self.first_codex_notice(bot.id, &tool, kind, version.as_deref(), &rules) {
                continue;
            }
            let text = why.map_or_else(
                || UNCHECKED.to_owned(),
                |why| refusal_text(&why, tool.server()),
            );
            self.post_channel_note(
                channel,
                &format!(
                    "Tu permiso para «{}» de «{}» no vale en este mensaje. {text}",
                    tool.tool(),
                    tool.server()
                ),
            );
        }
        if !clean() {
            return Launch::default();
        }
        for g in &grants {
            tracing::info!(bot = %bot.id, tool = %g.rule_name(), "herramienta MCP permitida en Codex por una regla");
            self.forget_codex_notices(bot.id, g);
            if let Some(blocked) = lock(&self.codex_blocked).get_mut(&bot.id) {
                blocked.remove(g);
            }
        }
        Launch {
            clean_person: true,
            grants,
        }
    }

    /// Codex acaba de bloquear `tool`. Se recuerda ya (el bot puede pedir permiso enseguida) y
    /// se explica a la persona sin parar el turno.
    pub(super) fn codex_blocked_tool(
        self: &Arc<Self>,
        bot: &Bot,
        channel: &Channel,
        engine: Arc<dyn Engine>,
        probe: Turn,
        launch: &Launch,
        tool: McpToolRef,
    ) {
        {
            let mut all = lock(&self.codex_blocked);
            let blocked = all.entry(bot.id).or_default();
            if blocked.len() < MAX_BLOCKED {
                blocked.insert(tool.clone());
            }
        }
        let (hub, bot, channel) = (self.clone(), bot.clone(), channel.clone());
        let clean = launch.clean_person;
        let granted = launch.grants.contains(&tool);
        tokio::spawn(async move {
            hub.explain_codex_block(
                &bot,
                &channel,
                engine.as_ref(),
                &probe,
                &tool,
                clean,
                granted,
            )
            .await;
        });
    }

    #[allow(clippy::too_many_arguments)]
    async fn explain_codex_block(
        &self,
        bot: &Bot,
        channel: &Channel,
        engine: &dyn Engine,
        probe: &Turn,
        tool: &McpToolRef,
        clean: bool,
        granted: bool,
    ) {
        let name = tool.rule_name();
        let checked = match engine.check_mcp_tools(probe, std::slice::from_ref(&name), true) {
            Some(check) => check.await,
            None => return,
        };
        let version = checked.as_ref().ok().and_then(|c| c.version.clone());
        let rules = self.rules_or_none(bot.id);
        let stance = stance(&rules, &name);
        let verdict = checked.map(|c| c.tools.into_iter().next());
        // `Some`: hay que dejar una propuesta; con el aviso, si no aclara qué hace.
        let mut propose: Option<bool> = None;
        let enough = matches!(&verdict, Ok(Some(Ok(offer))) if covered(&rules, offer));
        let (kind, text) = match (&stance, verdict) {
            (Stance::Restricted(rule), _) => (
                "regla",
                format!(
                    "Tu regla «{rule}» pide preguntar o denegar, y con este motor no hay forma de \
                     preguntarte a mitad del trabajo. Si quieres que te pregunte, cambia el motor \
                     del bot a «Codex (app-server)» en su ficha."
                ),
            ),
            (_, Err(why)) => {
                tracing::warn!(bot = %bot.id, "no se pudo comprobar la herramienta bloqueada: {why}");
                ("sin_comprobar", UNCHECKED.to_owned())
            }
            (_, Ok(Some(Err(why)))) => (refusal_kind(&why), refusal_text(&why, tool.server())),
            (_, Ok(None)) => return,
            (_, Ok(Some(Ok(_)))) if enough && granted => (
                "concedida",
                "Tu permiso está puesto y omaBOT se lo ha pasado a Codex, pero Codex la sigue \
                 bloqueando. Puede haber una norma de tu organización en Codex que lo impida. No \
                 hace falta que lo permitas otra vez."
                    .to_owned(),
            ),
            (_, Ok(Some(Ok(_)))) if enough && !clean => (
                "sin_aplicar",
                "Tu permiso está puesto, pero solo vale cuando lo pides tú en el chat y el bot \
                 no trae nada leído de fuera. No hace falta que lo permitas otra vez: pídeselo \
                 en un mensaje."
                    .to_owned(),
            ),
            (_, Ok(Some(Ok(_)))) if enough => (
                "ya_puesto",
                "Tu permiso está puesto, pero no estaba listo al empezar. Vuelve a pedírselo."
                    .to_owned(),
            ),
            (_, Ok(Some(Ok(_)))) if !clean => (
                "falta_fuera",
                "Falta tu permiso. Aquí no te lo propone omaBOT, porque no lo has pedido tú o el \
                 bot traía algo leído de fuera. Si quieres usarla, pídeselo tú en un mensaje."
                    .to_owned(),
            ),
            (_, Ok(Some(Ok(offer)))) => {
                propose = Some(!offer.declares_read_only);
                let left = format!(
                    "Te he dejado una propuesta para permitir solo esta herramienta, no el \
                     servidor entero. Si la aceptas, vuelve a pedírselo a {}: vale desde el \
                     siguiente mensaje.",
                    bot.name
                );
                if offer.declares_read_only {
                    ("falta", format!("Falta tu permiso. {left}"))
                } else {
                    let before = if stance == Stance::Allowed {
                        " La regla que ya tenías no lo avisaba, así que no basta."
                    } else {
                        ""
                    };
                    (
                        "falta_sin_aclarar",
                        format!(
                            "Falta tu permiso. Ojo: {}{before} {left}",
                            undeclared_warning(tool, &bot.name)
                        ),
                    )
                }
            }
        };
        if !self.first_codex_notice(bot.id, tool, kind, version.as_deref(), &rules) {
            return;
        }
        if let Some(undeclared) = propose {
            // El aviso va delante: es lo que la persona tiene que leer antes de aceptar.
            let reason = if undeclared {
                format!(
                    "{} Solo vale cuando se lo pides tú.",
                    undeclared_warning(tool, &bot.name)
                )
            } else {
                format!(
                    "Codex ha bloqueado «{}» de «{}» porque falta tu permiso. El servidor declara \
                     que solo consulta. Si aceptas, {} podrá usarla sin preguntarte cuando se lo \
                     pidas tú, con cualquier dato en la consulta.",
                    short(tool.tool()),
                    short(tool.server()),
                    short(&bot.name),
                )
            };
            let reason = with_warning(&reason, &combined(&rules, tool));
            let mut patch = BotPatch {
                add_permissions: vec![PermissionRule::new(Effect::Allow, name, "")],
                ..Default::default()
            };
            if undeclared {
                accept_undeclared(&mut patch, 0, &rules);
            }
            let pending = self
                .bot_proposals(false, Some(bot.id))
                .unwrap_or_default()
                .len();
            if let Err((_, e)) = self.propose_bot_update(bot, &bot.id.to_string(), patch, &reason) {
                tracing::warn!(bot = %bot.id, pending, "no se pudo proponer el permiso MCP: {e}");
                self.forget_codex_notices(bot.id, tool);
                self.post_channel_note(
                    channel,
                    &format!(
                        "Codex ha bloqueado «{}» de «{}». Falta tu permiso, pero no he podido \
                         dejarte la propuesta. Puedes añadir la regla «{}» en la ficha de {}, en \
                         Permisos, y leer ahí qué permite.",
                        tool.tool(),
                        tool.server(),
                        tool.rule_name(),
                        bot.name
                    ),
                );
                return;
            }
        }
        self.post_channel_note(
            channel,
            &format!(
                "Codex ha bloqueado «{}» de «{}». No lo ha bloqueado omaBOT. {text}",
                tool.tool(),
                tool.server()
            ),
        );
    }

    /// ¿Es la primera vez que se da este aviso con estas reglas, este motor y esta versión?
    fn first_codex_notice(
        &self,
        bot: BotId,
        tool: &McpToolRef,
        kind: &str,
        version: Option<&str>,
        rules: &[PermissionRule],
    ) -> bool {
        let name = tool.rule_name();
        let mine: Vec<String> = rules
            .iter()
            .filter(|r| touches(r, &name))
            .map(PermissionRule::describe)
            .collect();
        let now = serde_json::json!([ENGINE_CODEX, version, mine]).to_string();
        let key = format!("{NOTICE_PREFIX}{bot}.{kind}.{name}");
        let before = self.db(|s| s.get_setting(&key)).unwrap_or_default();
        if before.as_deref() == Some(now.as_str()) {
            return false;
        }
        if let Err(e) = self.db(|s| s.put_setting(&key, &now)) {
            tracing::warn!(%bot, "no se pudo apuntar el aviso de Codex: {e}");
        }
        true
    }

    /// El permiso ya funciona: si más adelante se quita y vuelve a hacer falta, se avisa.
    fn forget_codex_notices(&self, bot: BotId, tool: &McpToolRef) {
        for kind in [
            "falta",
            "falta_sin_aclarar",
            "ya_puesto",
            "sin_comprobar",
            "servidor_caido",
            "escribe",
        ] {
            let key = format!("{NOTICE_PREFIX}{bot}.{kind}.{}", tool.rule_name());
            let done = self.db(|s| match s.get_setting(&key)? {
                Some(v) if !v.is_empty() => s.put_setting(&key, ""),
                _ => Ok(()),
            });
            if let Err(e) = done {
                tracing::warn!(%bot, "no se pudo olvidar el aviso de Codex: {e}");
            }
        }
    }

    /// Lo que se le contesta a un bot con `codex` exec que quiere preguntar a la persona por una
    /// herramienta MCP suya: su respuesta no llegaría a Codex. `None` si pregunta otra cosa.
    pub(crate) fn useless_codex_card(
        &self,
        bot: &Bot,
        question: &str,
        approval: Option<&Approval>,
    ) -> Option<String> {
        if !self.uses_codex_exec(bot) {
            return None;
        }
        let action = approval.map(|a| a.action.trim().to_lowercase());
        let direct = action
            .as_deref()
            .is_some_and(|a| external(a.strip_prefix("tool:").unwrap_or(a)));
        let blocked = || {
            let text = format!(
                "{question} {} {}",
                action.as_deref().unwrap_or_default(),
                approval.map_or("", |a| a.scope.as_str())
            )
            .to_lowercase();
            let asks = approval.is_some()
                || ["permi", "autori", "aprob", "aprueb"]
                    .iter()
                    .any(|w| text.contains(w));
            asks && lock(&self.codex_blocked).get(&bot.id).is_some_and(|all| {
                all.iter().any(|t| {
                    has_word(&text, &t.rule_name().to_lowercase())
                        || has_word(&text, &t.tool().to_lowercase())
                })
            })
        };
        (direct || blocked()).then(|| {
            "No se lo he preguntado a la persona: su respuesta no desbloquearía esa herramienta. \
             Las herramientas de sus servidores MCP las bloquea Codex, no omaBOT, y solo valen \
             con una regla de permisos. Si aún no la has usado, llámala directamente. Si Codex la \
             ha bloqueado, omaBOT ya le explica a la persona en el chat qué puede hacer. No lo \
             vuelvas a pedir: sigue sin ella y cuéntale qué no has podido consultar."
                .to_owned()
        })
    }

    /// Comprueba, antes de proponer a la persona el cambio `patch`, que sus reglas `allow` sobre
    /// herramientas MCP sirvan de algo en un bot con `codex` exec. `Ok` con el motivo que tiene
    /// que leer ella, avisos incluidos; `Err` con lo que se le dice al bot.
    pub(crate) async fn check_codex_rule_proposal(
        &self,
        target: &str,
        patch: &mut BotPatch,
        reason: String,
    ) -> Result<String, String> {
        let wanted: Vec<(usize, PermissionRule)> = patch
            .add_permissions
            .iter()
            .cloned()
            .enumerate()
            .filter(|(_, r)| r.effect == Effect::Allow && external(&r.tool))
            .collect();
        // Sin motivo, la propuesta se rechaza después con su propio mensaje.
        if wanted.is_empty() || reason.trim().is_empty() {
            return Ok(reason);
        }
        let bot = self.find_bot(target).map_err(|(_, e)| e)?;
        let engine = patch.engine.as_deref().unwrap_or(bot.engine.as_str());
        let id = self.resolve_engine(engine.trim()).to_owned();
        if id != ENGINE_CODEX {
            return Ok(reason);
        }
        let no = |rule: &PermissionRule, why: &str| {
            format!(
                "No le he pedido ese permiso a la persona, porque no serviría. «{}»: {why} No \
                 insistas con la misma regla; cuéntaselo a la persona.",
                rule.pattern()
            )
        };
        if let Some((_, rule)) = wanted.iter().find(|(_, r)| !exact_allow(r)) {
            return Err(no(
                rule,
                "con Codex solo vale el nombre exacto de una herramienta \
                 (mcp__servidor__herramienta), sin comodines ni nada entre paréntesis.",
            ));
        }
        let built = self
            .build_engine_for_bot(&bot, &id, bot.model.as_deref())
            .await?;
        self.advise_codex_rules(&bot, built.as_ref(), patch, &wanted, reason, no)
            .await
    }

    async fn advise_codex_rules(
        &self,
        bot: &Bot,
        engine: &dyn Engine,
        patch: &mut BotPatch,
        wanted: &[(usize, PermissionRule)],
        reason: String,
        no: impl Fn(&PermissionRule, &str) -> String,
    ) -> Result<String, String> {
        let own_dir = lock(&self.turn_files)
            .get(&bot.id)
            .and_then(|slot| slot.cwd.clone());
        let cwd = match own_dir {
            Some(dir) => dir,
            None => self.bot_turn_dir(bot.id)?,
        };
        let turn = Turn {
            cwd: Some(cwd),
            env: self.secret_env(bot).await,
            ..Default::default()
        };
        let names: Vec<String> = wanted.iter().map(|(_, r)| r.tool.clone()).collect();
        let checked = match engine.check_mcp_tools(&turn, &names, true) {
            Some(check) => check.await,
            None => return Ok(reason),
        };
        let McpCheck { tools, .. } = checked.map_err(|e| {
            tracing::warn!(bot = %bot.id, "no se pudo comprobar la regla propuesta: {e}");
            match wanted.first() {
                Some((_, rule)) => no(rule, "omaBOT no ha podido comprobarlo con Codex."),
                None => e,
            }
        })?;
        let rules = self.rules_or_none(bot.id);
        let mut all = rules.clone();
        all.extend(patch.add_permissions.iter().cloned());
        let mut before = String::new();
        let mut after = String::new();
        for ((i, rule), tool) in wanted.iter().zip(tools) {
            match tool {
                Ok(offer) => {
                    if !offer.declares_read_only {
                        // De una en una: cada aviso tiene que caber entero y leerse.
                        if !before.is_empty() {
                            return Err(no(
                                rule,
                                "no aclara si solo consulta, y esas se proponen de una en una.",
                            ));
                        }
                        before = undeclared_warning(&offer.tool, &bot.name) + " ";
                        accept_undeclared(patch, *i, &rules);
                    }
                    if after.is_empty() {
                        after = combined(&all, &offer.tool);
                    }
                }
                Err(why) => {
                    let server = super::outflow::mcp_server(&rule.tool).unwrap_or_default();
                    return Err(no(rule, &refusal_text(&why, server)));
                }
            }
        }
        if before.is_empty() {
            return Ok(with_warning(&reason, &after));
        }
        let reason: String = (before + reason.trim())
            .chars()
            .take(omabot_proto::MAX_BOT_PROPOSAL_REASON_CHARS)
            .collect();
        Ok(with_warning(&reason, &after))
    }
}

/// La regla `i` que añade `patch` deja constancia de que la persona ha leído el aviso. Si ya
/// tenía la misma sin él, la sustituye con sus mismos orígenes.
fn accept_undeclared(patch: &mut BotPatch, i: usize, rules: &[PermissionRule]) {
    let Some(rule) = patch.add_permissions.get_mut(i) else {
        return;
    };
    let old = |r: &&PermissionRule| exact_allow(r) && r.tool.eq_ignore_ascii_case(&rule.tool);
    let mine = rules
        .iter()
        .filter(old)
        .find(|r| r.applies_to(Some(TurnOrigin::Person)));
    let (origins, replaced) = match mine {
        Some(r) => (r.origins.clone(), Some(r.clone())),
        None => (rule.origins.clone(), None),
    };
    rule.origins = origins;
    rule.note = Some(PermissionRule::undeclared_note(&rule.tool));
    patch.remove_permissions.extend(replaced);
}

/// `reason` con el aviso detrás, dentro del tope de una propuesta. El aviso va entero: lo que se
/// recorta es el motivo.
pub(crate) fn with_warning(reason: &str, warning: &str) -> String {
    if warning.is_empty() {
        return reason.to_owned();
    }
    let room = omabot_proto::MAX_BOT_PROPOSAL_REASON_CHARS.saturating_sub(warning.chars().count());
    reason.trim().chars().take(room).collect::<String>() + warning
}

fn short(text: &str) -> String {
    text.chars().take(50).collect()
}

#[cfg(test)]
mod tests;
