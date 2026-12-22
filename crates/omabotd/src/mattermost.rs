//! Contrato local para leer y publicar mensajes de Mattermost antes de integrar un
//! servidor real.
//!
//! `MemoryMattermost` es un doble determinista: no usa red, cuentas reales ni
//! credenciales. Todo acceso pasa por una [`Selection`] explícita (cuenta, equipo,
//! canales y permisos) y las referencias a mensajes y los cursores son opacos y
//! están ligados a esa cuenta, equipo y canal. Ver `docs/mattermost-local.md`.
//!
//! Una [`Selection`] es una concesión opaca: solo la emite el componente que autoriza
//! (aquí, `MemoryMattermost::grant`, visible solo dentro del crate) y el ámbito y los
//! permisos se guardan dentro de él, no en la selección. Quien consume el contrato no
//! puede fabricarla:
//!
//! ```compile_fail
//! use omabotd::mattermost::Selection;
//! let _ = Selection::new("cuenta-a", "equipo-1", ["general"]);
//! ```
//!
//! ```compile_fail
//! use omabotd::mattermost::Selection;
//! let _ = Selection { issuer: 0, id: 1 };
//! ```
//!
//! Ni concedérsela aunque tenga el doble en sus manos:
//!
//! ```compile_fail,E0624
//! use omabotd::mattermost::{MemoryMattermost, Permissions};
//! let mut mm = MemoryMattermost::new();
//! let _ = mm.grant("cuenta-a", "equipo-1", ["general"], Permissions::READ_POST);
//! ```
//!
//! Ni elevar los permisos que pidió:
//!
//! ```compile_fail
//! use omabotd::mattermost::Permissions;
//! let mut p = Permissions::READ;
//! p.post = true;
//! ```
//!
//! El `Debug` de los tipos que llevan contenido (mensajes, borradores, concesiones,
//! ámbitos, referencias y cursores) está redactado: no imprime texto, autor, cuenta,
//! equipo, canal, clave de cliente ni IDs opacos, para que un registro de depuración
//! no filtre conversaciones.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

/// Tamaño máximo de página al leer un canal.
pub const MAX_PAGE: usize = 50;

/// Permisos que se piden al conceder una selección. Solo se leen; no se pueden
/// modificar una vez creados.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Permissions {
    read: bool,
    post: bool,
}

impl Permissions {
    pub const NONE: Self = Self::new(false, false);
    pub const READ: Self = Self::new(true, false);
    pub const POST: Self = Self::new(false, true);
    pub const READ_POST: Self = Self::new(true, true);

    pub const fn new(read: bool, post: bool) -> Self {
        Self { read, post }
    }

    /// Leer mensajes de los canales seleccionados.
    pub const fn read(self) -> bool {
        self.read
    }

    /// Publicar mensajes en los canales seleccionados.
    pub const fn post(self) -> bool {
        self.post
    }
}

/// Concesión opaca de acceso. No tiene constructor público: la emite
/// `MemoryMattermost::grant` (en el daemon, el flujo en el que la persona elige
/// cuenta, equipo y canales) y solo vale en la instancia que la emitió. No lleva
/// dentro el ámbito ni los permisos, así que no se pueden cambiar desde fuera.
#[derive(Clone, Eq, PartialEq)]
pub struct Selection {
    issuer: u64,
    id: u64,
}

impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let _ = self.id;
        f.write_str("Selection(<redactado>)")
    }
}

/// Texto que sustituye a los datos redactados en `Debug`.
const REDACTED: &str = "<redactado>";

/// Lo que se concedió de verdad; vive solo dentro del doble.
#[derive(Clone)]
struct Grant {
    account: String,
    team: String,
    channels: BTreeSet<String>,
    permissions: Permissions,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("account", &REDACTED)
            .field("team", &REDACTED)
            .field("channels", &self.channels.len())
            .field("permissions", &self.permissions)
            .finish()
    }
}

impl Grant {
    fn scope(&self, channel: &str) -> Result<Scope, MattermostError> {
        if !self.channels.contains(channel) {
            return Err(MattermostError::ChannelUnavailable);
        }
        Ok(scope(&self.account, &self.team, channel))
    }

    fn covers(&self, scope: &Scope) -> bool {
        scope.account == self.account
            && scope.team == self.team
            && self.channels.contains(&scope.channel)
    }
}

/// Cuenta + equipo + canal: la unidad de aislamiento del doble.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
struct Scope {
    account: String,
    team: String,
    channel: String,
}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scope")
            .field("account", &REDACTED)
            .field("team", &REDACTED)
            .field("channel", &REDACTED)
            .finish()
    }
}

fn scope(account: &str, team: &str, channel: &str) -> Scope {
    Scope {
        account: account.to_string(),
        team: team.to_string(),
        channel: channel.to_string(),
    }
}

/// Referencia opaca a un mensaje. No revela su id remoto, cuenta, equipo ni canal.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct PostRef(String);

impl fmt::Debug for PostRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PostRef(<redactado>)")
    }
}

impl PostRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Reconstruye una referencia recibida de fuera; se valida al usarla.
    pub fn from_raw(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }
}

/// Cursor opaco de lectura, ligado a un canal concreto de una cuenta y equipo.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct Cursor(String);

impl fmt::Debug for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cursor(<redactado>)")
    }
}

impl Cursor {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Reconstruye un cursor recibido de fuera; se valida al usarlo.
    pub fn from_raw(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }
}

/// Mensaje tal y como lo ve quien tiene la selección. Su `Debug` solo muestra las
/// referencias opacas.
#[derive(Clone, Eq, PartialEq)]
pub struct PostView {
    pub reference: PostRef,
    pub channel: String,
    pub author: String,
    pub message: String,
    pub reply_to: Option<PostRef>,
}

impl fmt::Debug for PostView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostView")
            .field("reference", &self.reference)
            .field("channel", &REDACTED)
            .field("author", &REDACTED)
            .field("message", &REDACTED)
            .field("reply_to", &self.reply_to)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Page {
    pub posts: Vec<PostView>,
    /// Cursor para continuar. Si no hay mensajes nuevos, equivale al que se pasó.
    pub next: Cursor,
}

/// Mensaje que se quiere publicar. Su `Debug` solo muestra la referencia opaca a la
/// que responde.
#[derive(Clone, Eq, PartialEq)]
pub struct PostDraft {
    /// Clave de idempotencia elegida por quien publica (como `pending_post_id`).
    pub client_key: String,
    pub channel: String,
    pub message: String,
    pub reply_to: Option<PostRef>,
}

impl fmt::Debug for PostDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostDraft")
            .field("client_key", &REDACTED)
            .field("channel", &REDACTED)
            .field("message", &REDACTED)
            .field("reply_to", &self.reply_to)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MattermostError {
    InvalidSelection,
    EmptySelection,
    /// La selección no la emitió esta instancia (o ya no existe).
    UnknownSelection,
    ReadDenied,
    PostDenied,
    /// El canal no está en la selección o no existe en esa cuenta y equipo; no se
    /// distingue para no revelar canales ajenos. No repite el nombre del canal para
    /// que el error no lo lleve a los registros.
    ChannelUnavailable,
    /// La referencia no existe o pertenece a otra cuenta, equipo o canal.
    UnknownReference,
    /// El cursor no existe o se emitió para otra cuenta, equipo o canal.
    InvalidCursor,
    InvalidLimit,
    EmptyMessage,
    ClientKeyRequired,
    /// La misma clave de idempotencia ya se usó con otro contenido o destino.
    ClientKeyConflict,
    /// El mensaje se guardó, pero la respuesta se perdió; reintentar es seguro.
    ResponseLost,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PostFault {
    #[default]
    None,
    LoseResponseAfterCommit,
}

/// Contrato del conector. Los permisos de lectura y publicación son independientes.
pub trait MattermostClient {
    /// Lee mensajes posteriores al cursor (o desde el principio), en orden.
    fn read_channel(
        &mut self,
        selection: &Selection,
        channel: &str,
        cursor: Option<&Cursor>,
        limit: usize,
    ) -> Result<Page, MattermostError>;

    /// Devuelve un mensaje por referencia, solo si pertenece a la selección.
    fn get_post(
        &mut self,
        selection: &Selection,
        reference: &PostRef,
    ) -> Result<PostView, MattermostError>;

    /// Publica en un canal seleccionado. Repetir la misma clave devuelve el mismo mensaje.
    fn create_post(
        &mut self,
        selection: &Selection,
        draft: PostDraft,
    ) -> Result<PostView, MattermostError>;
}

#[derive(Clone)]
struct StoredPost {
    remote_id: String,
    author: String,
    message: String,
    reply_to: Option<String>,
    client_key: Option<String>,
}

impl fmt::Debug for StoredPost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredPost")
            .field("remote_id", &REDACTED)
            .field("author", &REDACTED)
            .field("message", &REDACTED)
            .field("reply_to", &self.reply_to.as_ref().map(|_| REDACTED))
            .field("client_key", &self.client_key.as_ref().map(|_| REDACTED))
            .finish()
    }
}

/// Identifica cada instancia del doble para que una selección no valga en otra.
static NEXT_ISSUER: AtomicU64 = AtomicU64::new(1);

/// Estado completamente sintético, aislado por cuenta, equipo y canal.
pub struct MemoryMattermost {
    issuer: u64,
    /// Selecciones concedidas por esta instancia: id -> ámbito y permisos.
    grants: BTreeMap<u64, Grant>,
    channels: BTreeMap<Scope, Vec<StoredPost>>,
    /// Referencia opaca -> (ámbito, id remoto), y su inversa para emitir siempre la misma.
    refs: BTreeMap<String, (Scope, String)>,
    refs_by_target: BTreeMap<(Scope, String), String>,
    /// Cursor opaco -> (ámbito, posición), y su inversa.
    cursors: BTreeMap<String, (Scope, usize)>,
    cursors_by_target: BTreeMap<(Scope, usize), String>,
    fault: PostFault,
    next_remote_id: u64,
}

impl Default for MemoryMattermost {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryMattermost {
    pub fn new() -> Self {
        Self {
            issuer: NEXT_ISSUER.fetch_add(1, Ordering::Relaxed),
            grants: BTreeMap::new(),
            channels: BTreeMap::new(),
            refs: BTreeMap::new(),
            refs_by_target: BTreeMap::new(),
            cursors: BTreeMap::new(),
            cursors_by_target: BTreeMap::new(),
            fault: PostFault::None,
            next_remote_id: 0,
        }
    }

    /// Concede una selección: es la única forma de obtener una [`Selection`]. En el
    /// daemon corresponde al flujo autorizado en el que la persona elige cuenta,
    /// equipo, canales y permisos; no forma parte de [`MattermostClient`] y solo es
    /// visible dentro del crate, así que quien recibe el doble no puede concederse
    /// acceso. Hasta que exista ese flujo, solo la usan las pruebas.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn grant(
        &mut self,
        account: impl Into<String>,
        team: impl Into<String>,
        channels: impl IntoIterator<Item = impl Into<String>>,
        permissions: Permissions,
    ) -> Result<Selection, MattermostError> {
        let account = account.into();
        let team = team.into();
        let channels: BTreeSet<String> = channels.into_iter().map(Into::into).collect();
        if account.is_empty() || team.is_empty() || channels.iter().any(String::is_empty) {
            return Err(MattermostError::InvalidSelection);
        }
        if channels.is_empty() {
            return Err(MattermostError::EmptySelection);
        }
        let id = self.grants.len() as u64 + 1;
        self.grants.insert(
            id,
            Grant {
                account,
                team,
                channels,
                permissions,
            },
        );
        Ok(Selection {
            issuer: self.issuer,
            id,
        })
    }

    /// Recupera lo concedido; rechaza selecciones de otra instancia.
    fn granted(&self, selection: &Selection) -> Result<Grant, MattermostError> {
        if selection.issuer != self.issuer {
            return Err(MattermostError::UnknownSelection);
        }
        self.grants
            .get(&selection.id)
            .cloned()
            .ok_or(MattermostError::UnknownSelection)
    }

    /// Crea un canal sintético vacío en una cuenta y equipo.
    pub fn add_channel(&mut self, account: &str, team: &str, channel: &str) {
        self.channels
            .entry(scope(account, team, channel))
            .or_default();
    }

    /// Siembra un mensaje sintético de otra persona. Crea el canal si no existe.
    pub fn seed_post(
        &mut self,
        account: &str,
        team: &str,
        channel: &str,
        author: &str,
        message: &str,
    ) {
        self.next_remote_id += 1;
        let post = StoredPost {
            remote_id: format!("remote-{}", self.next_remote_id),
            author: author.to_string(),
            message: message.to_string(),
            reply_to: None,
            client_key: None,
        };
        self.channels
            .entry(scope(account, team, channel))
            .or_default()
            .push(post);
    }

    pub fn set_fault(&mut self, fault: PostFault) {
        self.fault = fault;
    }

    /// Número total de mensajes en todas las cuentas: sirve para comprobar que un
    /// rechazo no tiene efectos.
    pub fn post_count(&self) -> usize {
        self.channels.values().map(Vec::len).sum()
    }

    fn post_ref(&mut self, scope: &Scope, remote_id: &str) -> PostRef {
        let key = (scope.clone(), remote_id.to_string());
        if let Some(existing) = self.refs_by_target.get(&key) {
            return PostRef(existing.clone());
        }
        let opaque = format!("mmref-{}", self.refs.len() + 1);
        self.refs.insert(opaque.clone(), key.clone());
        self.refs_by_target.insert(key, opaque.clone());
        PostRef(opaque)
    }

    fn cursor(&mut self, scope: &Scope, position: usize) -> Cursor {
        let key = (scope.clone(), position);
        if let Some(existing) = self.cursors_by_target.get(&key) {
            return Cursor(existing.clone());
        }
        let opaque = format!("mmcur-{}", self.cursors.len() + 1);
        self.cursors.insert(opaque.clone(), key.clone());
        self.cursors_by_target.insert(key, opaque.clone());
        Cursor(opaque)
    }

    fn view(&mut self, scope: &Scope, post: &StoredPost) -> PostView {
        let reply_to = post
            .reply_to
            .as_ref()
            .map(|remote_id| self.post_ref(scope, remote_id));
        PostView {
            reference: self.post_ref(scope, &post.remote_id),
            channel: scope.channel.clone(),
            author: post.author.clone(),
            message: post.message.clone(),
            reply_to,
        }
    }

    /// Resuelve una referencia solo si su ámbito está dentro de la selección.
    fn resolve(
        &self,
        grant: &Grant,
        reference: &PostRef,
    ) -> Result<(Scope, String), MattermostError> {
        match self.refs.get(reference.as_str()) {
            Some((scope, remote_id)) if grant.covers(scope) => {
                Ok((scope.clone(), remote_id.clone()))
            }
            _ => Err(MattermostError::UnknownReference),
        }
    }

    fn existing_channel(&self, grant: &Grant, channel: &str) -> Result<Scope, MattermostError> {
        let scope = grant.scope(channel)?;
        if !self.channels.contains_key(&scope) {
            return Err(MattermostError::ChannelUnavailable);
        }
        Ok(scope)
    }
}

impl MattermostClient for MemoryMattermost {
    fn read_channel(
        &mut self,
        selection: &Selection,
        channel: &str,
        cursor: Option<&Cursor>,
        limit: usize,
    ) -> Result<Page, MattermostError> {
        let grant = self.granted(selection)?;
        if !grant.permissions.read {
            return Err(MattermostError::ReadDenied);
        }
        if limit == 0 || limit > MAX_PAGE {
            return Err(MattermostError::InvalidLimit);
        }
        let scope = self.existing_channel(&grant, channel)?;
        let start = match cursor {
            None => 0,
            Some(cursor) => match self.cursors.get(cursor.as_str()) {
                Some((cursor_scope, position)) if *cursor_scope == scope => *position,
                _ => return Err(MattermostError::InvalidCursor),
            },
        };
        let stored: Vec<StoredPost> = self
            .channels
            .get(&scope)
            .map(|posts| posts.iter().skip(start).take(limit).cloned().collect())
            .unwrap_or_default();
        let end = start + stored.len();
        let posts = stored.iter().map(|post| self.view(&scope, post)).collect();
        Ok(Page {
            posts,
            next: self.cursor(&scope, end),
        })
    }

    fn get_post(
        &mut self,
        selection: &Selection,
        reference: &PostRef,
    ) -> Result<PostView, MattermostError> {
        let grant = self.granted(selection)?;
        if !grant.permissions.read {
            return Err(MattermostError::ReadDenied);
        }
        let (scope, remote_id) = self.resolve(&grant, reference)?;
        let post = self
            .channels
            .get(&scope)
            .and_then(|posts| posts.iter().find(|p| p.remote_id == remote_id))
            .cloned()
            .ok_or(MattermostError::UnknownReference)?;
        Ok(self.view(&scope, &post))
    }

    fn create_post(
        &mut self,
        selection: &Selection,
        draft: PostDraft,
    ) -> Result<PostView, MattermostError> {
        let grant = self.granted(selection)?;
        if !grant.permissions.post {
            return Err(MattermostError::PostDenied);
        }
        if draft.client_key.is_empty() {
            return Err(MattermostError::ClientKeyRequired);
        }
        if draft.message.trim().is_empty() {
            return Err(MattermostError::EmptyMessage);
        }
        let scope = self.existing_channel(&grant, &draft.channel)?;
        let reply_to = match &draft.reply_to {
            None => None,
            Some(reference) => {
                let (reply_scope, remote_id) = self.resolve(&grant, reference)?;
                // Un hilo no cruza canales: la referencia debe ser del canal destino.
                if reply_scope != scope {
                    return Err(MattermostError::UnknownReference);
                }
                Some(remote_id)
            }
        };
        let existing = self.channels.get(&scope).and_then(|posts| {
            posts
                .iter()
                .find(|p| p.client_key.as_deref() == Some(draft.client_key.as_str()))
                .cloned()
        });
        if let Some(existing) = existing {
            if existing.message != draft.message || existing.reply_to != reply_to {
                return Err(MattermostError::ClientKeyConflict);
            }
            return Ok(self.view(&scope, &existing));
        }
        self.next_remote_id += 1;
        let post = StoredPost {
            remote_id: format!("remote-{}", self.next_remote_id),
            author: grant.account.clone(),
            message: draft.message,
            reply_to,
            client_key: Some(draft.client_key),
        };
        self.channels
            .entry(scope.clone())
            .or_default()
            .push(post.clone());
        let view = self.view(&scope, &post);
        if self.fault == PostFault::LoseResponseAfterCommit {
            self.fault = PostFault::None;
            return Err(MattermostError::ResponseLost);
        }
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RW: Permissions = Permissions::READ_POST;

    /// Dos cuentas con canales de igual nombre, dos equipos y un canal privado.
    fn fixture() -> MemoryMattermost {
        let mut mm = MemoryMattermost::new();
        mm.seed_post("cuenta-a", "equipo-1", "general", "ana", "hola a");
        mm.seed_post("cuenta-a", "equipo-1", "general", "beto", "segundo a");
        mm.seed_post("cuenta-a", "equipo-1", "general", "ana", "tercero a");
        mm.seed_post("cuenta-a", "equipo-1", "privado", "ana", "secreto a");
        mm.seed_post("cuenta-a", "equipo-2", "general", "ana", "otro equipo");
        mm.seed_post("cuenta-b", "equipo-1", "general", "carla", "hola b");
        mm.add_channel("cuenta-a", "equipo-1", "vacio");
        mm
    }

    fn selection(
        mm: &mut MemoryMattermost,
        account: &str,
        channels: &[&str],
        permissions: Permissions,
    ) -> Selection {
        mm.grant(account, "equipo-1", channels.iter().copied(), permissions)
            .unwrap()
    }

    fn draft(key: &str, message: &str) -> PostDraft {
        PostDraft {
            client_key: key.into(),
            channel: "general".into(),
            message: message.into(),
            reply_to: None,
        }
    }

    fn messages(page: &Page) -> Vec<&str> {
        page.posts.iter().map(|p| p.message.as_str()).collect()
    }

    #[test]
    fn selection_requires_account_team_and_channels() {
        let mut mm = fixture();
        assert_eq!(
            mm.grant("", "equipo-1", ["general"], RW),
            Err(MattermostError::InvalidSelection)
        );
        assert_eq!(
            mm.grant("cuenta-a", "", ["general"], RW),
            Err(MattermostError::InvalidSelection)
        );
        assert_eq!(
            mm.grant("cuenta-a", "equipo-1", [""], RW),
            Err(MattermostError::InvalidSelection)
        );
        assert_eq!(
            mm.grant("cuenta-a", "equipo-1", Vec::<String>::new(), RW),
            Err(MattermostError::EmptySelection)
        );
    }

    #[test]
    fn selections_only_work_in_the_instance_that_granted_them() {
        let mut issuer = fixture();
        let mut other = fixture();
        let foreign = selection(&mut issuer, "cuenta-a", &["general"], RW);
        // La otra instancia tiene el mismo id de concesión, pero no la reconoce.
        let _own = selection(&mut other, "cuenta-a", &["privado"], Permissions::NONE);
        let before = other.post_count();
        assert_eq!(
            other.read_channel(&foreign, "general", None, 10),
            Err(MattermostError::UnknownSelection)
        );
        assert_eq!(
            other.create_post(&foreign, draft("k1", "x")),
            Err(MattermostError::UnknownSelection)
        );
        assert_eq!(other.post_count(), before);
        // Clonar no amplía nada: el clon es la misma concesión.
        let copy = foreign.clone();
        assert_eq!(
            issuer.read_channel(&copy, "privado", None, 10),
            Err(MattermostError::ChannelUnavailable)
        );
        // El Debug no expone cuenta, equipo, canales ni permisos.
        let sentinel = selection(&mut issuer, "cuenta-sentinel", &["canal-sentinel"], RW);
        let sentinel_id = sentinel.id.to_string();
        let hidden = [
            "mmsel-",
            sentinel_id.as_str(),
            "cuenta-sentinel",
            "equipo-sentinel",
            "canal-sentinel",
            "read",
            "post",
        ];
        let debug = format!("{sentinel:?}");
        let pretty_debug = format!("{sentinel:#?}");
        for output in [&debug, &pretty_debug] {
            for value in hidden {
                assert!(!output.contains(value), "{output}");
            }
        }
    }

    #[test]
    fn read_and_post_permissions_are_independent_and_denials_have_no_effect() {
        let mut mm = fixture();
        let post_only = selection(&mut mm, "cuenta-a", &["general"], Permissions::POST);
        assert_eq!(
            mm.read_channel(&post_only, "general", None, 10),
            Err(MattermostError::ReadDenied)
        );
        let created = mm.create_post(&post_only, draft("k1", "nuevo")).unwrap();
        assert_eq!(
            mm.get_post(&post_only, &created.reference),
            Err(MattermostError::ReadDenied)
        );

        let read_only = selection(&mut mm, "cuenta-a", &["general"], Permissions::READ);
        let before = mm.post_count();
        assert_eq!(
            mm.create_post(&read_only, draft("k2", "no")),
            Err(MattermostError::PostDenied)
        );
        assert_eq!(mm.post_count(), before);
        assert_eq!(
            mm.get_post(&read_only, &created.reference).unwrap().message,
            "nuevo"
        );
    }

    #[test]
    fn only_selected_channels_of_the_account_and_team_are_visible() {
        let mut mm = fixture();
        let a = selection(&mut mm, "cuenta-a", &["general", "vacio"], RW);
        let page = mm.read_channel(&a, "general", None, 10).unwrap();
        assert_eq!(messages(&page), ["hola a", "segundo a", "tercero a"]);
        assert!(
            mm.read_channel(&a, "vacio", None, 10)
                .unwrap()
                .posts
                .is_empty()
        );
        assert_eq!(
            mm.read_channel(&a, "privado", None, 10),
            Err(MattermostError::ChannelUnavailable)
        );
        // Un canal seleccionado que no existe se rechaza igual que uno no seleccionado.
        let ghost = selection(&mut mm, "cuenta-a", &["fantasma"], RW);
        assert_eq!(
            mm.read_channel(&ghost, "fantasma", None, 10),
            Err(MattermostError::ChannelUnavailable)
        );

        let b = selection(&mut mm, "cuenta-b", &["general"], RW);
        let page_b = mm.read_channel(&b, "general", None, 10).unwrap();
        assert_eq!(messages(&page_b), ["hola b"]);

        let team_2 = mm.grant("cuenta-a", "equipo-2", ["general"], RW).unwrap();
        let page_t2 = mm.read_channel(&team_2, "general", None, 10).unwrap();
        assert_eq!(messages(&page_t2), ["otro equipo"]);
    }

    #[test]
    fn references_are_opaque_and_rejected_outside_their_selection() {
        let mut mm = fixture();
        let a = selection(&mut mm, "cuenta-a", &["general", "privado"], RW);
        let private_ref = mm.read_channel(&a, "privado", None, 10).unwrap().posts[0]
            .reference
            .clone();
        assert!(private_ref.as_str().starts_with("mmref-"));
        assert!(!private_ref.as_str().contains("remote"));
        assert!(!private_ref.as_str().contains("privado"));

        // Misma cuenta, pero sin ese canal en la selección.
        let only_general = selection(&mut mm, "cuenta-a", &["general"], RW);
        assert_eq!(
            mm.get_post(&only_general, &private_ref),
            Err(MattermostError::UnknownReference)
        );
        // Otra cuenta con un canal del mismo nombre.
        let b = selection(&mut mm, "cuenta-b", &["general", "privado"], RW);
        assert_eq!(
            mm.get_post(&b, &private_ref),
            Err(MattermostError::UnknownReference)
        );
        // Otro equipo de la misma cuenta.
        let team_2 = mm.grant("cuenta-a", "equipo-2", ["privado"], RW).unwrap();
        assert_eq!(
            mm.get_post(&team_2, &private_ref),
            Err(MattermostError::UnknownReference)
        );
        // Referencia inventada: mismo error, sin distinguir si existe.
        assert_eq!(
            mm.get_post(&a, &PostRef::from_raw("mmref-999")),
            Err(MattermostError::UnknownReference)
        );
        assert_eq!(mm.get_post(&a, &private_ref).unwrap().message, "secreto a");
    }

    #[test]
    fn cursor_pages_deterministically_and_retries_return_the_same_page() {
        let mut mm = fixture();
        let a = selection(&mut mm, "cuenta-a", &["general"], RW);
        let first = mm.read_channel(&a, "general", None, 2).unwrap();
        assert_eq!(messages(&first), ["hola a", "segundo a"]);
        let second = mm
            .read_channel(&a, "general", Some(&first.next), 2)
            .unwrap();
        assert_eq!(messages(&second), ["tercero a"]);
        // Reintento con el mismo cursor: mismo resultado y mismas referencias.
        let retry = mm
            .read_channel(&a, "general", Some(&first.next), 2)
            .unwrap();
        assert_eq!(retry, second);
        // Sin novedades, el cursor no avanza.
        let idle = mm
            .read_channel(&a, "general", Some(&second.next), 2)
            .unwrap();
        assert!(idle.posts.is_empty());
        assert_eq!(idle.next, second.next);
        // Un mensaje nuevo aparece al continuar desde el último cursor.
        mm.seed_post("cuenta-a", "equipo-1", "general", "beto", "cuarto a");
        let after = mm
            .read_channel(&a, "general", Some(&second.next), 2)
            .unwrap();
        assert_eq!(messages(&after), ["cuarto a"]);

        assert_eq!(
            mm.read_channel(&a, "general", None, 0),
            Err(MattermostError::InvalidLimit)
        );
        assert_eq!(
            mm.read_channel(&a, "general", None, MAX_PAGE + 1),
            Err(MattermostError::InvalidLimit)
        );
    }

    #[test]
    fn cursors_are_rejected_in_other_channels_accounts_or_when_forged() {
        let mut mm = fixture();
        let a = selection(&mut mm, "cuenta-a", &["general", "privado"], RW);
        let cursor = mm.read_channel(&a, "general", None, 1).unwrap().next;
        assert_eq!(
            mm.read_channel(&a, "privado", Some(&cursor), 10),
            Err(MattermostError::InvalidCursor)
        );
        let b = selection(&mut mm, "cuenta-b", &["general"], RW);
        assert_eq!(
            mm.read_channel(&b, "general", Some(&cursor), 10),
            Err(MattermostError::InvalidCursor)
        );
        assert_eq!(
            mm.read_channel(&a, "general", Some(&Cursor::from_raw("mmcur-999")), 10),
            Err(MattermostError::InvalidCursor)
        );
    }

    #[test]
    fn lost_response_retry_returns_committed_post_without_duplicate() {
        let mut mm = fixture();
        let a = selection(&mut mm, "cuenta-a", &["general"], RW);
        let before = mm.post_count();
        mm.set_fault(PostFault::LoseResponseAfterCommit);
        assert_eq!(
            mm.create_post(&a, draft("k1", "aviso")),
            Err(MattermostError::ResponseLost)
        );
        let retry = mm.create_post(&a, draft("k1", "aviso")).unwrap();
        let again = mm.create_post(&a, draft("k1", "aviso")).unwrap();
        assert_eq!(retry, again);
        assert_eq!(retry.author, "cuenta-a");
        assert_eq!(mm.post_count(), before + 1);
        assert_eq!(
            mm.create_post(&a, draft("k1", "otro texto")),
            Err(MattermostError::ClientKeyConflict)
        );
        assert_eq!(mm.post_count(), before + 1);
    }

    #[test]
    fn foreign_destinations_and_reply_targets_are_rejected_without_effects() {
        let mut mm = fixture();
        let a = selection(&mut mm, "cuenta-a", &["general", "privado"], RW);
        let in_private = mm.read_channel(&a, "privado", None, 1).unwrap().posts[0]
            .reference
            .clone();
        let in_general = mm.read_channel(&a, "general", None, 1).unwrap().posts[0]
            .reference
            .clone();
        let before = mm.post_count();

        let mut other_channel = draft("k1", "x");
        other_channel.channel = "aleatorio".into();
        assert_eq!(
            mm.create_post(&a, other_channel),
            Err(MattermostError::ChannelUnavailable)
        );

        // Responder en «general» a un mensaje de «privado» cruzaría canales.
        let mut cross = draft("k2", "x");
        cross.reply_to = Some(in_private);
        assert_eq!(
            mm.create_post(&a, cross),
            Err(MattermostError::UnknownReference)
        );

        // Otra cuenta no puede responder con una referencia de la cuenta A.
        let b = selection(&mut mm, "cuenta-b", &["general"], RW);
        let mut foreign = draft("k3", "x");
        foreign.reply_to = Some(in_general.clone());
        assert_eq!(
            mm.create_post(&b, foreign),
            Err(MattermostError::UnknownReference)
        );

        assert_eq!(
            mm.create_post(&a, draft("", "x")),
            Err(MattermostError::ClientKeyRequired)
        );
        assert_eq!(
            mm.create_post(&a, draft("k4", "   ")),
            Err(MattermostError::EmptyMessage)
        );
        assert_eq!(mm.post_count(), before);

        let mut reply = draft("k5", "respuesta");
        reply.reply_to = Some(in_general.clone());
        let created = mm.create_post(&a, reply).unwrap();
        assert_eq!(created.reply_to, Some(in_general));
        assert_eq!(mm.post_count(), before + 1);
    }

    /// Lo que puede hacer quien consume el contrato: solo usar el trait con la
    /// selección recibida (no puede llamar a `grant`; ver el doctest del módulo).
    fn consumer_attempts(
        client: &mut dyn MattermostClient,
        selection: &Selection,
    ) -> Vec<Result<(), MattermostError>> {
        let to = |channel: &str| {
            let mut d = draft("k-consumidor", "hola");
            d.channel = channel.into();
            d
        };
        let (general, private) = (to("general"), to("privado"));
        vec![
            client
                .read_channel(selection, "general", None, 10)
                .map(drop),
            client.create_post(selection, general).map(drop),
            client
                .read_channel(selection, "privado", None, 10)
                .map(drop),
            client.create_post(selection, private).map(drop),
        ]
    }

    #[test]
    fn a_consumer_cannot_widen_the_scope_or_permissions_it_was_granted() {
        let mut mm = fixture();
        let granted = selection(&mut mm, "cuenta-a", &["general"], Permissions::READ);
        let before = mm.post_count();
        assert_eq!(
            consumer_attempts(&mut mm, &granted),
            [
                Ok(()),
                Err(MattermostError::PostDenied),
                Err(MattermostError::ChannelUnavailable),
                Err(MattermostError::PostDenied),
            ]
        );
        assert_eq!(mm.post_count(), before);
    }

    #[test]
    fn a_selection_granted_by_another_instance_is_not_accepted() {
        let mut own = fixture();
        let self_granted = selection(&mut own, "cuenta-a", &["general", "privado"], RW);
        let mut target = fixture();
        let _legit = selection(&mut target, "cuenta-a", &["general"], Permissions::NONE);
        let before = target.post_count();
        for result in consumer_attempts(&mut target, &self_granted) {
            assert_eq!(result, Err(MattermostError::UnknownSelection));
        }
        assert_eq!(target.post_count(), before);
    }

    #[test]
    fn debug_output_never_contains_content_or_scope() {
        const SENTINEL: &str = "CENTINELA";
        let account = format!("{SENTINEL}-cuenta");
        let team = format!("{SENTINEL}-equipo");
        let channel = format!("{SENTINEL}-canal");
        let mut mm = MemoryMattermost::new();
        mm.seed_post(
            &account,
            &team,
            &channel,
            &format!("{SENTINEL}-autor"),
            &format!("{SENTINEL}-texto"),
        );
        let sel = mm
            .grant(account.as_str(), team.as_str(), [channel.as_str()], RW)
            .unwrap();
        let page = mm.read_channel(&sel, &channel, None, 10).unwrap();
        let draft = PostDraft {
            client_key: format!("{SENTINEL}-clave"),
            channel: channel.clone(),
            message: format!("{SENTINEL}-borrador"),
            reply_to: Some(page.posts[0].reference.clone()),
        };
        let reply = mm.create_post(&sel, draft.clone()).unwrap();
        let grant = mm.granted(&sel).unwrap();
        let scope = grant.scope(&channel).unwrap();
        let stored = mm.channels[&scope].clone();
        let missing = mm.read_channel(&sel, &format!("{SENTINEL}-ajeno"), None, 10);
        assert_eq!(missing, Err(MattermostError::ChannelUnavailable));

        let outputs = [
            format!("{sel:?}"),
            format!("{page:?}"),
            format!("{:#?}", page.posts[0]),
            format!("{reply:?}"),
            format!("{draft:?}"),
            format!("{stored:?}"),
            format!("{grant:?}"),
            format!("{scope:?}"),
            format!("{missing:?}"),
        ];
        for output in &outputs {
            assert!(!output.contains(SENTINEL), "{output}");
            assert!(!output.contains("remote-"), "{output}");
        }
        assert!(outputs[2].contains(REDACTED), "{}", outputs[2]);
        assert!(outputs[4].contains(REDACTED), "{}", outputs[4]);
    }
}
