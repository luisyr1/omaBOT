//! Canales del equipo con instrucciones, carpeta y miembros propios (#257).
//!
//! - **Instrucciones**: `<datos>/channels/<id>/CHANNEL.md`, con el mismo enfoque que la
//!   identidad de los bots (ver `crate::identity`): el fichero es la fuente de verdad, se lee en
//!   cada turno y entra en el prompt como sección `# Este canal`, detrás de la identidad.
//! - **Carpeta**: el directorio de los turnos del canal si el bot no tiene una tarea activa
//!   (ver `Hub::turn_workdir`).
//! - **Miembros**: qué bots están. Quién responde un mensaje lo decide [`pick_responder`].
//!
//! Los canales directos (`Channel.bot_id`) no se crean ni se editan aquí: son de su bot.

use omabot_proto::{
    Bot, BotId, CHANNEL_FILE, Channel, ChannelSpec, DEFAULT_CHANNEL, Event, MAX_BOT_REPLIES,
    MAX_CHANNEL_BYTES, MAX_CHANNEL_DESCRIPTION, MAX_CHANNEL_NAME, MENTION_EVERYONE, Reply,
    ReplyMode,
};
use omabot_store::ChannelFields;
use uuid::Uuid;

use super::{Failure, Hub, bad, expand_home, identity_failure, not_found, trimmed};

/// Prefijo reservado a los canales directos (`dm-<id>`).
const DIRECT_PREFIX: &str = "dm-";

/// Cambios de [`omabot_proto::Request::UpdateChannel`]: `None` deja el campo como está.
#[derive(Debug, Default)]
pub(crate) struct ChannelChanges {
    pub name: Option<String>,
    pub description: Option<String>,
    pub members: Option<Vec<BotId>>,
    pub instructions: Option<String>,
    pub workdir: Option<String>,
    pub reply_mode: Option<ReplyMode>,
    pub max_bot_replies: Option<u32>,
}

/// Normaliza el nombre de un canal: sin `#`, en minúsculas y con guiones en lugar de espacios.
/// Admite letras (también con tilde o ñ), cifras, `-` y `_`, hasta [`MAX_CHANNEL_NAME`]
/// caracteres. `dm-…` está reservado a los canales directos.
pub(crate) fn channel_name(raw: &str) -> Result<String, Failure> {
    let name = omabot_proto::normalize_channel_ref(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    if name.is_empty() {
        return Err(bad("el canal necesita nombre"));
    }
    if name.chars().count() > MAX_CHANNEL_NAME {
        return Err(bad(format!(
            "el nombre del canal no puede pasar de {MAX_CHANNEL_NAME} caracteres"
        )));
    }
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        return Err(bad(
            "el nombre del canal solo admite letras, cifras, «-» y «_»",
        ));
    }
    if name.starts_with(DIRECT_PREFIX) || Uuid::parse_str(&name).is_ok() {
        return Err(bad(format!("«{name}» está reservado")));
    }
    Ok(name)
}

/// `hay` empieza por `needle` sin distinguir mayúsculas; devuelve lo que queda detrás.
fn strip_prefix_ci<'a>(hay: &'a str, needle: &str) -> Option<&'a str> {
    let mut rest = hay.char_indices();
    for n in needle.chars() {
        let (_, h) = rest.next()?;
        if !h.to_lowercase().eq(n.to_lowercase()) {
            return None;
        }
    }
    Some(match rest.next() {
        Some((i, _)) => &hay[i..],
        None => "",
    })
}

/// A quién se dirige una `@` que va al principio o tras un carácter que no es letra ni cifra:
/// `Some(Some(bot))` si nombra a un miembro (gana el nombre más largo), `Some(None)` si es
/// `@todos` (o un sinónimo de [`MENTION_EVERYONE`]) y `None` si no nombra a nadie. El nombre
/// tiene que terminar donde acaba la palabra.
fn mention_at<'a>(after: &str, by_len: &[&'a Bot]) -> Option<Option<&'a Bot>> {
    let word_ends = |rest: &str| {
        !rest
            .chars()
            .next()
            .is_some_and(|n| n.is_alphanumeric() || n == '_' || n == '-')
    };
    if let Some(bot) = by_len
        .iter()
        .find(|b| strip_prefix_ci(after, &b.name).is_some_and(word_ends))
    {
        return Some(Some(*bot));
    }
    MENTION_EVERYONE
        .iter()
        .any(|alias| strip_prefix_ci(after, alias).is_some_and(word_ends))
        .then_some(None)
}

/// Recorre las menciones de `text`, en orden. Ver [`mention_at`].
fn mentions<'a>(text: &str, members: &'a [Bot]) -> Vec<Option<&'a Bot>> {
    let mut by_len: Vec<&Bot> = members.iter().collect();
    by_len.sort_by_key(|b| std::cmp::Reverse(b.name.chars().count()));
    let mut out = Vec::new();
    let mut prev: Option<char> = None;
    for (i, c) in text.char_indices() {
        if c == '@'
            && !prev.is_some_and(char::is_alphanumeric)
            && let Some(hit) = mention_at(&text[i + 1..], &by_len)
        {
            out.push(hit);
        }
        prev = Some(c);
    }
    out
}

/// El primer miembro mencionado con `@nombre` en `text` (sin distinguir mayúsculas). La
/// arroba tiene que ir al principio o tras un carácter que no sea letra ni cifra (así un correo
/// no cuenta) y el nombre, terminar donde acaba la palabra. Si dos nombres encajan (`@Ana` y
/// `@Ana María`), gana el más largo. `@todos` no cuenta aquí (ver [`addressed`]).
pub(crate) fn mentioned<'a>(text: &str, members: &'a [Bot]) -> Option<&'a Bot> {
    mentions(text, members).into_iter().flatten().next()
}

/// Los miembros a los que se dirige `text`: los mencionados, en el orden del texto y sin
/// repetir; con `@todos`, todos los miembros en el orden del canal. Vacío si no menciona a
/// ningún miembro.
pub(crate) fn addressed<'a>(text: &str, members: &'a [Bot]) -> Vec<&'a Bot> {
    let found = mentions(text, members);
    if found.iter().any(Option::is_none) {
        return members.iter().collect();
    }
    let mut out: Vec<&Bot> = Vec::new();
    for bot in found.into_iter().flatten() {
        if !out.iter().any(|b| b.id == bot.id) {
            out.push(bot);
        }
    }
    out
}

/// Quién responde un mensaje en un canal del equipo con estos miembros (bots activos, en el
/// orden del canal):
///
/// 1. el primer miembro mencionado con `@nombre`;
/// 2. si no hay mención, el principal si es miembro;
/// 3. si no, el primer miembro.
///
/// Las menciones a quien no es miembro no cuentan. Con `members` vacío no responde nadie (el
/// daemon pasa la lista de todo el equipo cuando el canal no tiene miembros).
pub(crate) fn pick_responder<'a>(
    text: &str,
    members: &'a [Bot],
    front: Option<&Bot>,
) -> Option<&'a Bot> {
    mentioned(text, members)
        .or_else(|| front.and_then(|f| members.iter().find(|b| b.id == f.id)))
        .or_else(|| members.first())
}

impl Hub {
    /// Un canal del equipo por nombre o id (los directos no se editan).
    pub(super) fn team_channel(&self, reference: &str) -> Result<Channel, Failure> {
        let ch = self
            .dbx(|s| s.find_channel(reference))?
            .ok_or_else(|| not_found(format!("no existe el canal {reference}")))?;
        if ch.bot_id.is_some() {
            return Err(bad("los canales directos son de su bot y no se editan"));
        }
        Ok(ch)
    }

    /// Miembros válidos: bots activos, sin repetir y en el orden dado.
    fn validate_members(&self, members: Vec<BotId>) -> Result<Vec<BotId>, Failure> {
        let mut out: Vec<BotId> = Vec::with_capacity(members.len());
        for id in members {
            if out.contains(&id) {
                continue;
            }
            if self.dbx(|s| s.get_bot(id))?.is_none() {
                return Err(bad(format!("no existe el bot {id}")));
            }
            out.push(id);
        }
        Ok(out)
    }

    fn validate_description(description: Option<String>) -> Result<Option<String>, Failure> {
        let d = trimmed(description);
        if d.as_ref().is_some_and(|d| {
            d.chars().count() > MAX_CHANNEL_DESCRIPTION || d.contains(['\n', '\r'])
        }) {
            return Err(bad(format!(
                "la descripción del canal es una línea de {MAX_CHANNEL_DESCRIPTION} caracteres como mucho"
            )));
        }
        Ok(d)
    }

    fn check_max_bot_replies(max: Option<u32>) -> Result<Option<u32>, Failure> {
        if max.is_some_and(|m| m > MAX_BOT_REPLIES) {
            return Err(bad(format!(
                "el límite de respuestas encadenadas entre bots va de 0 a {MAX_BOT_REPLIES}"
            )));
        }
        Ok(max)
    }

    fn check_instructions(text: &str) -> Result<(), Failure> {
        if text.len() > MAX_CHANNEL_BYTES {
            return Err(bad(format!(
                "{CHANNEL_FILE} no puede pasar de {} KiB",
                MAX_CHANNEL_BYTES / 1024
            )));
        }
        Ok(())
    }

    /// `create_channel`: crea un canal del equipo y, si trae instrucciones, su `CHANNEL.md`.
    pub(super) fn create_channel(&self, spec: ChannelSpec) -> Result<Reply, Failure> {
        let name = channel_name(&spec.name)?;
        let instructions = spec.instructions.unwrap_or_default().trim().to_owned();
        Self::check_instructions(&instructions)?;
        let fields = ChannelFields {
            name,
            description: Self::validate_description(spec.description)?,
            workdir: trimmed(spec.workdir).map(expand_home).transpose()?,
            members: self.validate_members(spec.members)?,
            reply_mode: spec.reply_mode,
            max_bot_replies: Self::check_max_bot_replies(spec.max_bot_replies)?,
        };
        super::check_chosen_folder(fields.workdir.as_deref(), None, false)?;
        let channel = self.dbx(|s| s.create_team_channel(&fields))?;
        if !instructions.is_empty() {
            self.identity
                .write_channel_file(channel.id, &instructions)
                .map_err(identity_failure)?;
        }
        tracing::info!(channel = %channel.id, "canal #{} creado", channel.name);
        self.emit(Event::ChannelCreated {
            channel: channel.clone(),
        });
        Ok(Reply::Channel { channel })
    }

    /// `update_channel`: cambia lo que venga; lo demás se queda como está.
    pub(super) fn update_channel(
        &self,
        reference: &str,
        changes: ChannelChanges,
    ) -> Result<Reply, Failure> {
        let current = self.team_channel(reference)?;
        let mut fields = ChannelFields::of(&current);
        if let Some(name) = changes.name {
            let name = channel_name(&name)?;
            if current.name == DEFAULT_CHANNEL && name != DEFAULT_CHANNEL {
                return Err(bad(format!("#{DEFAULT_CHANNEL} no se puede renombrar")));
            }
            fields.name = name;
        }
        if let Some(d) = changes.description {
            fields.description = Self::validate_description(Some(d))?;
        }
        if let Some(w) = changes.workdir {
            fields.workdir = trimmed(Some(w)).map(expand_home).transpose()?;
            super::check_chosen_folder(
                fields.workdir.as_deref(),
                current.workdir.as_deref(),
                false,
            )?;
        }
        if let Some(m) = changes.members {
            fields.members = self.validate_members(m)?;
        }
        if let Some(mode) = changes.reply_mode {
            fields.reply_mode = mode;
        }
        if let Some(max) = changes.max_bot_replies {
            fields.max_bot_replies = Self::check_max_bot_replies(Some(max))?;
        }
        let instructions = changes.instructions.map(|t| t.trim().to_owned());
        if let Some(t) = &instructions {
            Self::check_instructions(t)?;
        }
        let channel = self
            .dbx(|s| s.update_channel(current.id, &fields))?
            .ok_or_else(|| not_found(format!("no existe el canal {reference}")))?;
        if let Some(t) = instructions {
            self.identity
                .write_channel_file(channel.id, &t)
                .map_err(identity_failure)?;
        }
        tracing::info!(channel = %channel.id, "canal #{} actualizado", channel.name);
        self.emit(Event::ChannelUpdated {
            channel: channel.clone(),
        });
        Ok(Reply::Channel { channel })
    }

    /// `archive_channel`: lo archiva (o lo recupera). Su historial y su `CHANNEL.md` se quedan.
    pub(super) fn archive_channel(
        &self,
        reference: &str,
        archived: bool,
    ) -> Result<Reply, Failure> {
        let current = self.team_channel(reference)?;
        if current.name == DEFAULT_CHANNEL {
            return Err(bad(format!("#{DEFAULT_CHANNEL} no se puede archivar")));
        }
        let channel = self
            .dbx(|s| s.set_channel_archived(current.id, archived))?
            .ok_or_else(|| not_found(format!("no existe el canal {reference}")))?;
        tracing::info!(channel = %channel.id, archived, "canal #{}", channel.name);
        self.emit(Event::ChannelUpdated {
            channel: channel.clone(),
        });
        Ok(Reply::Channel { channel })
    }

    /// `get_channel`: el canal y su `CHANNEL.md`.
    pub(super) fn get_channel(&self, reference: &str) -> Result<Reply, Failure> {
        let channel = self
            .dbx(|s| s.find_channel(reference))?
            .ok_or_else(|| not_found(format!("no existe el canal {reference}")))?;
        let instructions = self
            .identity
            .channel_file(channel.id)
            .map_err(identity_failure)?;
        Ok(Reply::ChannelInfo {
            channel,
            instructions,
        })
    }

    /// Miembros activos de un canal del equipo, en su orden. Sin miembros (o si ninguno sigue
    /// en el equipo), todos los bots activos.
    pub(super) fn channel_members(&self, channel: &Channel) -> Result<Vec<Bot>, Failure> {
        let bots = self.dbx(|s| s.list_bots())?;
        let members: Vec<Bot> = channel
            .members
            .iter()
            .filter_map(|id| bots.iter().find(|b| b.id == *id).cloned())
            .collect();
        Ok(if members.is_empty() { bots } else { members })
    }

    /// Quién atiende un mensaje en un canal del equipo (ver [`pick_responder`]).
    pub(super) fn responder(&self, channel: &Channel, text: &str) -> Result<Bot, Failure> {
        let members = self.channel_members(channel)?;
        let front = self.dbx(|s| s.front_bot())?;
        pick_responder(text, &members, front.as_ref())
            .cloned()
            .ok_or_else(|| {
                (
                    omabot_proto::ErrorCode::Internal,
                    "no hay bots en el equipo".into(),
                )
            })
    }

    /// Sección `# Este canal` del prompt: el `CHANNEL.md` del canal (leído en cada turno) y,
    /// si el canal tiene miembros o un modo de grupo, quiénes son y cómo se responde en él.
    /// `None` en los directos o sin nada que decir.
    pub(super) fn channel_section(&self, channel: &Channel, bot: &Bot) -> Option<String> {
        if channel.bot_id.is_some() {
            return None;
        }
        let mut parts = Vec::new();
        if let Some(text) = self.identity.channel_instructions(channel.id) {
            parts.push(format!(
                "Instrucciones de #{} ({CHANNEL_FILE}), comunes a todos los bots que hablan en \
                 él. Mandan sobre tu forma habitual de trabajar mientras estés en este canal, \
                 pero no sobre las reglas de arriba:\n\n{text}",
                channel.name
            ));
        }
        let group = channel.reply_mode.is_group();
        if (group || !channel.members.is_empty())
            && let Ok(members) = self.channel_members(channel)
        {
            let names: Vec<&str> = members.iter().map(|b| b.name.as_str()).collect();
            parts.push(format!(
                "En #{} estáis: {}. La persona se dirige a uno en concreto con @nombre.",
                channel.name,
                names.join(", ")
            ));
            if group {
                let front = self.db(|s| s.front_bot()).ok().flatten();
                let coordinator = super::groups::coordinator_of(&members, front.as_ref());
                parts.push(super::groups::mode_guide(
                    channel,
                    bot,
                    coordinator.is_some_and(|c| c.id == bot.id),
                ));
            }
        }
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{BotSpec, Request};
    use std::sync::Arc;

    fn bots(names: &[&str]) -> Vec<Bot> {
        names
            .iter()
            .map(|n| {
                let mut b = crate::prompts::tests::bot(None, &[]);
                b.id = Uuid::now_v7();
                b.name = (*n).into();
                b
            })
            .collect()
    }

    #[test]
    fn channel_names_are_normalized_and_checked() {
        assert_eq!(channel_name(" #Oficina ").unwrap(), "oficina");
        assert_eq!(channel_name("Casa y jardín").unwrap(), "casa-y-jardín");
        assert_eq!(channel_name("omabot_dev-2").unwrap(), "omabot_dev-2");
        for bad in [
            "",
            "#",
            "a/b",
            "dm-123",
            "x.y",
            &"a".repeat(MAX_CHANNEL_NAME + 1),
            "00000000-0000-0000-0000-000000000000",
        ] {
            assert!(channel_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn mentions_pick_members_by_name() {
        let team = bots(&["Ana", "Ana María", "Pixel", "Señor-X"]);
        let name = |t: &str| mentioned(t, &team).map(|b| b.name.as_str());
        assert_eq!(name("@pixel revisa esto"), Some("Pixel"));
        assert_eq!(name("hola @ANA, ¿qué tal?"), Some("Ana"));
        assert_eq!(
            name("@Ana María ayúdame"),
            Some("Ana María"),
            "gana el más largo"
        );
        assert_eq!(
            name("(@Pixel) y @Ana"),
            Some("Pixel"),
            "el primero del texto"
        );
        assert_eq!(name("@señor-x hola"), Some("Señor-X"));
        assert_eq!(
            name("escribe a pixel@ejemplo.org"),
            None,
            "un correo no es mención"
        );
        assert_eq!(name("@Pixeles"), None, "tiene que acabar la palabra");
        assert_eq!(name("@Nadie hola"), None);
        assert_eq!(name("sin menciones"), None);
        assert_eq!(name("@"), None);
    }

    #[test]
    fn responder_rule() {
        let team = bots(&["Coordi", "Agenda", "Redactor"]);
        let front = team[0].clone();
        let members = [team[1].clone(), team[2].clone()];
        // Mención a un miembro: ese.
        let who =
            |t: &str, m: &[Bot], f: Option<&Bot>| pick_responder(t, m, f).map(|b| b.name.clone());
        assert_eq!(
            who("@redactor un correo", &members, Some(&front)).as_deref(),
            Some("Redactor")
        );
        // Mención a quien no es miembro: no cuenta; el principal no está → el primer miembro.
        assert_eq!(
            who("@Coordi hola", &members, Some(&front)).as_deref(),
            Some("Agenda")
        );
        // Sin mención y el principal es miembro: el principal.
        assert_eq!(who("hola", &team, Some(&front)).as_deref(), Some("Coordi"));
        assert_eq!(who("hola", &[], Some(&front)), None);
    }

    async fn ask(hub: &Hub, req: Request) -> Reply {
        hub.handle(req).await.0
    }

    fn channel_of(r: Reply) -> Channel {
        match r {
            Reply::Channel { channel } => channel,
            other => panic!("esperaba Channel: {other:?}"),
        }
    }

    fn err_code(r: &Reply) -> Option<omabot_proto::ErrorCode> {
        match r {
            Reply::Error { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// Lo que responde el motor falso a `/system` (su prompt de sistema) en un canal.
    async fn system_reply(hub: &Arc<Hub>, channel: &str, text: &str) -> (BotId, String) {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: channel.into(),
                text: text.into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted {
            bot_id, reply_id, ..
        } = reply
        else {
            panic!("esperaba MessageAccepted: {reply:?}")
        };
        let crate::hub::After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        hub.clone().run_turn(job).await;
        let (_, status) = hub
            .await_turn(reply_id, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        match status {
            crate::hub::TurnStatus::Done { text } => (bot_id, text),
            other => panic!("turno: {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_edit_and_archive_channels() {
        let hub = Hub::for_tests();
        let agenda = hub.test_bot("Agenda", &[]);
        let mut events = hub.subscribe();
        let dir = tempfile::tempdir().unwrap();
        let ch = channel_of(
            ask(
                &hub,
                Request::CreateChannel(ChannelSpec {
                    description: Some("Trabajo de oficina".into()),
                    members: vec![agenda.id, agenda.id],
                    instructions: Some("  Tono formal y de usted.\n".into()),
                    workdir: Some(dir.path().to_string_lossy().into_owned()),
                    ..ChannelSpec::new("#Oficina")
                }),
            )
            .await,
        );
        assert_eq!(ch.name, "oficina");
        assert_eq!(ch.members, vec![agenda.id], "sin repetidos");
        assert!(matches!(
            events.try_recv(),
            Ok(Event::ChannelCreated { .. })
        ));
        let Reply::ChannelInfo { instructions, .. } = ask(
            &hub,
            Request::GetChannel {
                channel: "oficina".into(),
            },
        )
        .await
        else {
            panic!("esperaba ChannelInfo")
        };
        assert_eq!(instructions.content, "Tono formal y de usted.");
        assert!(instructions.path.ends_with("CHANNEL.md"));

        // La carpeta del canal es un repositorio con AGENTS.md: entra como «# Proyecto» (#153).
        let mut system = String::new();
        assert_eq!(
            hub.turn_workdir(&agenda, Some(&ch), &mut system).await,
            Some(dir.path().to_path_buf())
        );
        assert!(system.is_empty(), "sin AGENTS.md no hay sección: {system}");
        std::fs::write(dir.path().join("AGENTS.md"), "Facturas en euros.\n").unwrap();
        hub.turn_workdir(&agenda, Some(&ch), &mut system).await;
        assert!(
            system.contains("# Proyecto") && system.contains("Facturas en euros."),
            "{system}"
        );

        // Errores: nombre repetido, bot inexistente, carpeta inexistente, directo, #general.
        for (req, code) in [
            (
                Request::CreateChannel(ChannelSpec::new("oficina")),
                omabot_proto::ErrorCode::Conflict,
            ),
            (
                Request::CreateChannel(ChannelSpec {
                    members: vec![Uuid::now_v7()],
                    ..ChannelSpec::new("otro")
                }),
                omabot_proto::ErrorCode::BadRequest,
            ),
            (
                Request::CreateChannel(ChannelSpec {
                    workdir: Some("/no/existe/omabot".into()),
                    ..ChannelSpec::new("otro")
                }),
                omabot_proto::ErrorCode::BadRequest,
            ),
            (
                Request::ArchiveChannel {
                    channel: agenda.channel_id.unwrap().to_string(),
                    archived: true,
                },
                omabot_proto::ErrorCode::BadRequest,
            ),
            (
                Request::ArchiveChannel {
                    channel: DEFAULT_CHANNEL.into(),
                    archived: true,
                },
                omabot_proto::ErrorCode::BadRequest,
            ),
            (
                Request::UpdateChannel {
                    channel: DEFAULT_CHANNEL.into(),
                    name: Some("todos".into()),
                    description: None,
                    members: None,
                    instructions: None,
                    workdir: None,
                    reply_mode: None,
                    max_bot_replies: None,
                },
                omabot_proto::ErrorCode::BadRequest,
            ),
        ] {
            let r = ask(&hub, req).await;
            assert_eq!(err_code(&r), Some(code), "{r:?}");
        }

        // Editar: solo cambia lo que viene; vacío borra.
        let up = channel_of(
            ask(
                &hub,
                Request::UpdateChannel {
                    channel: ch.id.to_string(),
                    name: Some("despacho".into()),
                    description: None,
                    members: Some(vec![]),
                    instructions: Some(String::new()),
                    workdir: Some(String::new()),
                    reply_mode: None,
                    max_bot_replies: None,
                },
            )
            .await,
        );
        assert_eq!(up.name, "despacho");
        assert_eq!(up.description.as_deref(), Some("Trabajo de oficina"));
        assert!(up.members.is_empty() && up.workdir.is_none());
        assert_eq!(hub.identity.channel_instructions(ch.id), None);
        assert!(matches!(
            events.try_recv(),
            Ok(Event::ChannelUpdated { .. })
        ));

        // Archivar: deja de listarse y no admite mensajes; se puede recuperar.
        let archived = channel_of(
            ask(
                &hub,
                Request::ArchiveChannel {
                    channel: "despacho".into(),
                    archived: true,
                },
            )
            .await,
        );
        assert!(archived.archived);
        let Reply::Channels { channels } = ask(&hub, Request::ListChannels).await else {
            panic!()
        };
        assert!(channels.iter().all(|c| c.id != ch.id));
        let r = ask(
            &hub,
            Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: "despacho".into(),
                text: "hola".into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            },
        )
        .await;
        assert_eq!(err_code(&r), Some(omabot_proto::ErrorCode::BadRequest));
        let back = channel_of(
            ask(
                &hub,
                Request::ArchiveChannel {
                    channel: "despacho".into(),
                    archived: false,
                },
            )
            .await,
        );
        assert!(!back.archived);
    }

    /// Criterio de aceptación de #257: el mismo bot responde de forma distinta en dos canales
    /// con instrucciones distintas (el motor falso devuelve su prompt de sistema con `/system`).
    #[tokio::test]
    async fn same_bot_differs_between_channels_and_routes_by_mention() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let lumi = hub
            .create_bot(BotSpec {
                soul: Some("Alma de Lumi.".into()),
                ..BotSpec::new("Lumi")
            })
            .unwrap();
        let office_dir = tempfile::tempdir().unwrap();
        let office_path = office_dir.path().to_string_lossy().into_owned();
        for (name, text, workdir) in [
            ("oficina", "Habla de usted.", Some(office_path.clone())),
            ("casa", "Tutea y usa emojis.", None),
        ] {
            channel_of(
                ask(
                    &hub,
                    Request::CreateChannel(ChannelSpec {
                        members: vec![lumi.id],
                        instructions: Some(text.into()),
                        workdir,
                        ..ChannelSpec::new(name)
                    }),
                )
                .await,
            );
        }
        let (who, office) = system_reply(&hub, "oficina", "/system").await;
        assert_eq!(
            who, lumi.id,
            "el principal no es miembro: el primer miembro"
        );
        let (_, home) = system_reply(&hub, "casa", "/system").await;
        assert_ne!(office, home);
        let pos = |p: &str, needle: &str| {
            p.find(needle)
                .unwrap_or_else(|| panic!("falta {needle}: {p}"))
        };
        assert!(pos(&office, "Alma de Lumi.") < pos(&office, "# Este canal"));
        assert!(pos(&office, "# Este canal") < pos(&office, "Habla de usted."));
        assert!(pos(&office, "Habla de usted.") < pos(&office, "# Contexto"));
        assert!(!office.contains("Tutea") && !home.contains("de usted"));
        assert!(office.contains("En #oficina estáis: Lumi."), "{office}");

        // Sin tarea activa se usa la carpeta del canal o, si no tiene, la del bot.
        let (_, cwd) = system_reply(&hub, "oficina", "/cwd").await;
        assert_eq!(cwd, office_path);
        let (_, cwd) = system_reply(&hub, "casa", "/cwd").await;
        assert_eq!(cwd, hub.identity.bot_dir(lumi.id).to_string_lossy());

        // Un cambio a mano en CHANNEL.md vale desde el siguiente mensaje.
        let casa = hub.dbx(|s| s.find_channel("casa")).unwrap().unwrap();
        std::fs::write(
            hub.identity.channel_dir(casa.id).join(CHANNEL_FILE),
            "Habla en verso.",
        )
        .unwrap();
        let (_, home) = system_reply(&hub, "casa", "/system").await;
        assert!(home.contains("Habla en verso."), "{home}");

        // #general (sin miembros: todo el equipo): el principal o el mencionado.
        let (who, general) = system_reply(&hub, "general", "/system").await;
        assert_eq!(who, coordi.id);
        assert!(!general.contains("# Este canal"), "{general}");
        let (who, _) = system_reply(&hub, "general", "@lumi /system").await;
        assert_eq!(who, lumi.id);
        // En #casa, mencionar a quien no es miembro no cambia nada.
        let (who, _) = system_reply(&hub, "casa", "@Coordi hola").await;
        assert_eq!(who, lumi.id);

        // Con el principal como miembro y sin mención, responde él.
        hub.update_channel(
            "casa",
            ChannelChanges {
                members: Some(vec![lumi.id, coordi.id]),
                ..Default::default()
            },
        )
        .unwrap();
        let (who, _) = system_reply(&hub, "casa", "hola").await;
        assert_eq!(who, coordi.id);
        // Si sus miembros se retiran, el canal pasa a ser de todo el equipo.
        hub.test_delete(&lumi);
        let casa = hub.dbx(|s| s.find_channel("casa")).unwrap().unwrap();
        assert_eq!(hub.responder(&casa, "hola").unwrap().id, coordi.id);
    }
}
