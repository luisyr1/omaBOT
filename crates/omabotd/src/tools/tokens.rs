//! Tokens efímeros de herramientas.
//!
//! El daemon acuña un token por turno y bot. El token:
//! - son 256 bits aleatorios de `/dev/urandom` en hexadecimal;
//! - solo vive en memoria del daemon (nunca en la base de datos ni en los logs);
//! - va ligado a un bot concreto (solo se guarda su id; el resto se lee del store en cada uso);
//! - se revoca al soltar su [`Grant`] (cuando termina el turno) y caduca a las
//!   [`MAX_TOKEN_TTL`] como red de seguridad.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omabot_proto::{BotId, MessageId, ToolToken};

/// Vida máxima de un token aunque el turno no termine.
pub const MAX_TOKEN_TTL: Duration = Duration::from_secs(12 * 60 * 60);

struct Entry {
    bot_id: BotId,
    turn: Option<MessageId>,
    /// El motor pudo iniciar una acción aun sin emitir ToolUse (#749).
    invoked: bool,
    expires: Instant,
    /// El turno lleva el puente de permisos del motor (#70): puede usar `approval_prompt`.
    bridge: bool,
    /// Credencial del adaptador del motor (#189), que el agente no recibe: solo vale para
    /// `approval_prompt` y dice, sin mirar la llamada, que la petición es suya.
    adapter: bool,
    /// Turno de ronda (#219): solo las herramientas de leer y proponer.
    round: bool,
    /// Turno de rutina con herramientas propias (#354): las capacidades del bot se estrechan
    /// a estas en cada uso (ver `permissions::narrow`).
    only: Option<Vec<String>>,
}

type Table = Arc<Mutex<HashMap<String, Entry>>>;

fn lock(t: &Table) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
    t.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Default)]
pub struct Tokens {
    table: Table,
}

impl Tokens {
    /// Acuña un token para el bot con la vida máxima por defecto.
    #[cfg(test)]
    pub fn mint(&self, bot_id: BotId) -> std::io::Result<Grant> {
        self.mint_with_ttl(bot_id, MAX_TOKEN_TTL)
    }

    #[cfg(test)]
    pub fn mint_with_ttl(&self, bot_id: BotId, ttl: Duration) -> std::io::Result<Grant> {
        self.mint_with(bot_id, ttl, false)
    }

    /// Acuña un token; con `bridge`, el turno puede pedir permisos del motor (#70).
    #[cfg(test)]
    pub fn mint_with(&self, bot_id: BotId, ttl: Duration, bridge: bool) -> std::io::Result<Grant> {
        self.mint_narrowed(bot_id, ttl, bridge, None)
    }

    /// Como [`Self::mint_with`], con las capacidades del bot estrechadas a `only` (#354).
    pub fn mint_narrowed(
        &self,
        bot_id: BotId,
        ttl: Duration,
        bridge: bool,
        only: Option<Vec<String>>,
    ) -> std::io::Result<Grant> {
        self.mint_entry(bot_id, ttl, bridge, false, false, only)
    }

    /// Acuña un token de ronda (#219): sin puente y limitado a las herramientas de ronda.
    pub fn mint_round(&self, bot_id: BotId, ttl: Duration) -> std::io::Result<Grant> {
        self.mint_entry(bot_id, ttl, false, false, true, None)
    }

    /// Acuña la credencial del adaptador de un motor (#189): solo para `approval_prompt`.
    pub fn mint_adapter(&self, bot_id: BotId, ttl: Duration) -> std::io::Result<Grant> {
        self.mint_entry(bot_id, ttl, true, true, false, None)
    }

    fn mint_entry(
        &self,
        bot_id: BotId,
        ttl: Duration,
        bridge: bool,
        adapter: bool,
        round: bool,
        only: Option<Vec<String>>,
    ) -> std::io::Result<Grant> {
        let token = random_token()?;
        let now = Instant::now();
        let mut table = lock(&self.table);
        // Limpieza perezosa de los caducados.
        table.retain(|_, e| e.expires > now);
        table.insert(
            token.clone(),
            Entry {
                bot_id,
                turn: None,
                invoked: false,
                expires: now + ttl,
                bridge,
                adapter,
                round,
                only,
            },
        );
        Ok(Grant {
            token: ToolToken::new(token),
            table: self.table.clone(),
        })
    }

    /// Antes de autenticar una llamada, bajo el mismo cerrojo que la revocación.
    /// Si el relevo ganó la carrera, la validación posterior rechazará el token.
    pub fn note_invocation(&self, token: &ToolToken, bot: BotId) {
        if let Some(entry) = lock(&self.table).get_mut(token.expose())
            && entry.bot_id == bot
        {
            entry.invoked = true;
        }
    }

    /// ¿Existe el token, no ha caducado y es de `bot_id`?
    pub fn validate(&self, token: &ToolToken, bot_id: BotId) -> bool {
        let mut table = lock(&self.table);
        let Some(entry) = table.get(token.expose()) else {
            return false;
        };
        if entry.expires <= Instant::now() {
            table.remove(token.expose());
            return false;
        }
        entry.bot_id == bot_id
    }

    /// ¿Lleva el token el puente de permisos del motor? (Se valida antes con `validate`.)
    pub fn bridges(&self, token: &ToolToken) -> bool {
        lock(&self.table)
            .get(token.expose())
            .is_some_and(|e| e.bridge && e.expires > Instant::now())
    }

    /// ¿Es la credencial del adaptador de un motor? (Se valida antes con `validate`.)
    pub fn is_adapter(&self, token: &ToolToken) -> bool {
        lock(&self.table)
            .get(token.expose())
            .is_some_and(|e| e.adapter)
    }

    /// ¿Es un token de ronda? (Se valida antes con `validate`.) Ante la duda, sí: mejor
    /// quitar herramientas que darlas.
    pub fn is_round(&self, token: &ToolToken) -> bool {
        lock(&self.table)
            .get(token.expose())
            .is_none_or(|e| e.round)
    }

    /// Capacidades a las que se estrecha el bot con este token (#354), si las hay. (Se
    /// valida antes con `validate`.)
    pub fn only(&self, token: &ToolToken) -> Option<Vec<String>> {
        lock(&self.table)
            .get(token.expose())
            .and_then(|e| e.only.clone())
    }

    pub fn turn(&self, token: &ToolToken) -> Option<MessageId> {
        lock(&self.table)
            .get(token.expose())
            .filter(|e| e.expires > Instant::now())?
            .turn
    }

    /// Valores de los tokens vivos, para redactarlos si aparecen en algún texto.
    pub fn live_values(&self) -> Vec<String> {
        lock(&self.table).keys().cloned().collect()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        lock(&self.table).len()
    }
}

/// Token vivo. Al soltarlo, el token deja de valer.
pub struct Grant {
    token: ToolToken,
    table: Table,
}

impl Grant {
    pub fn token(&self) -> &ToolToken {
        &self.token
    }

    /// Cierra el acceso antes de decidir un relevo. Si ya caducó, no podemos
    /// afirmar que no se usara.
    pub fn revoke_unused(&self) -> bool {
        lock(&self.table)
            .remove(self.token.expose())
            .is_some_and(|entry| !entry.invoked)
    }

    pub fn bind_turn(&self, turn: MessageId) {
        if let Some(entry) = lock(&self.table).get_mut(self.token.expose()) {
            entry.turn = Some(turn);
        }
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        lock(&self.table).remove(self.token.expose());
    }
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Grant([oculto])")
    }
}

fn random_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> BotId {
        uuid::Uuid::now_v7()
    }

    #[test]
    fn mint_validate_revoke() {
        let tokens = Tokens::default();
        let b = id();
        let grant = tokens.mint(b).unwrap();
        assert_eq!(grant.token().expose().len(), 64);
        assert!(tokens.validate(grant.token(), b));
        assert!(!tokens.bridges(grant.token()), "sin puente por defecto");
        let bridged = tokens.mint_with(b, MAX_TOKEN_TTL, true).unwrap();
        assert!(tokens.bridges(bridged.token()));
        assert!(!tokens.is_adapter(bridged.token()));
        let adapter = tokens.mint_adapter(b, MAX_TOKEN_TTL).unwrap();
        assert!(tokens.bridges(adapter.token()) && tokens.is_adapter(adapter.token()));
        drop((bridged, adapter));
        assert_eq!(tokens.live_values(), [grant.token().expose().to_owned()]);
        // Otro bot con el mismo token: no.
        assert!(!tokens.validate(grant.token(), id()));
        // Token inventado: no.
        assert!(!tokens.validate(&ToolToken::new("x"), b));
        let copy = grant.token().clone();
        drop(grant);
        assert!(!tokens.validate(&copy, b));
        assert_eq!(tokens.len(), 0);
    }

    #[test]
    fn handoff_requires_an_unused_grant_and_rejects_late_calls() {
        let tokens = Tokens::default();
        let bot = id();
        let original = tokens.mint(bot).unwrap();
        tokens.note_invocation(original.token(), bot);
        assert!(!original.revoke_unused());
        let next = tokens.mint(bot).unwrap();
        assert_ne!(original.token(), next.token());
        assert!(!tokens.validate(original.token(), bot));
        assert!(next.revoke_unused());
        tokens.note_invocation(next.token(), bot);
        assert!(!tokens.validate(next.token(), bot));
        assert!(!next.revoke_unused());
    }

    #[test]
    fn tokens_are_unique_and_expire() {
        let tokens = Tokens::default();
        let b = id();
        let a = tokens.mint(b).unwrap();
        let c = tokens.mint_with_ttl(b, Duration::ZERO).unwrap();
        assert_ne!(a.token(), c.token());
        assert!(!tokens.validate(c.token(), b));
        assert!(tokens.validate(a.token(), b));
    }

    #[test]
    fn debug_hides_token() {
        let tokens = Tokens::default();
        let g = tokens.mint(id()).unwrap();
        let secret = g.token().expose().to_owned();
        assert!(!format!("{g:?} {:?}", g.token()).contains(&secret));
    }
}
