//! Política local del futuro cliente MCP (#134), sin registro en el daemon.
//!
//! Cada instancia pertenece a una conexión de identidad estable. Cambiar de destino
//! exige otra instancia. El daemon aporta el bot efectivo y sus capacidades vigentes
//! en cada consulta, también al delegar o ejecutar una rutina. Listar no da permiso.
//! Solo se admiten operaciones revisadas localmente para ese bot y esquema exacto.
//! Las descripciones y pistas remotas ni siquiera forman parte de la decisión.
//! Una operación sensible seguirá necesitando la revisión de la acción antes de
//! enviarla. Este corte solo simula el envío en memoria.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use omabot_proto::{BotId, plugin_capability};
use serde_json::Value;

/// Sin conexión habilitada ni operaciones revisadas por defecto.
#[derive(Default)]
pub struct Policy {
    connection: String,
    catalog: BTreeMap<String, Value>,
    reviews: HashMap<BotId, HashMap<String, Review>>,
}

enum Review {
    Pending(Arc<()>),
    Approved,
}

/// La identidad de la solicitud solo vale en la instancia que la abrió.
/// Se conserva localmente mientras se espera la respuesta.
pub struct PendingReview {
    bot: BotId,
    name: String,
    version: Arc<()>,
}

impl fmt::Debug for Policy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Policy").finish_non_exhaustive()
    }
}

impl Policy {
    pub fn new(connection: String) -> Self {
        Self {
            connection,
            ..Self::default()
        }
    }

    /// Sustituye el catálogo completo. Un nombre ambiguo se considera ausente.
    /// Si una operación desaparece o cambia, ni volver al esquema anterior la reactiva.
    pub fn refresh(&mut self, tools: impl IntoIterator<Item = (String, Value)>) {
        let mut next = BTreeMap::new();
        let mut duplicates = HashSet::new();
        for (name, schema) in tools {
            if next.insert(name.clone(), schema).is_some() {
                duplicates.insert(name);
            }
        }
        next.retain(|name, schema| {
            !name.trim().is_empty() && schema.is_object() && !duplicates.contains(name)
        });
        for reviews in self.reviews.values_mut() {
            reviews.retain(|name, _| {
                next.contains_key(name) && next.get(name) == self.catalog.get(name)
            });
        }
        self.catalog = next;
    }

    /// Una solicitud nueva sustituye a la pendiente para ese bot y operación.
    pub fn begin_review(
        &mut self,
        bot: BotId,
        name: &str,
        schema: &Value,
    ) -> Option<PendingReview> {
        if self.connection.trim().is_empty() || self.catalog.get(name) != Some(schema) {
            return None;
        }
        let reviews = self.reviews.entry(bot).or_default();
        if matches!(reviews.get(name), Some(Review::Approved)) {
            return None;
        }
        let version = Arc::new(());
        reviews.insert(name.to_owned(), Review::Pending(Arc::clone(&version)));
        Some(PendingReview {
            bot,
            name: name.to_owned(),
            version,
        })
    }

    /// Solo para decisiones locales. No modifica las capacidades del bot.
    pub fn record_review(&mut self, request: PendingReview) -> bool {
        let Some(review) = self
            .reviews
            .get_mut(&request.bot)
            .and_then(|reviews| reviews.get_mut(&request.name))
        else {
            return false;
        };
        if !matches!(review, Review::Pending(v) if Arc::ptr_eq(v, &request.version)) {
            return false;
        }
        *review = Review::Approved;
        true
    }

    pub fn revoke(&mut self, bot: BotId, name: &str) {
        if let Some(reviews) = self.reviews.get_mut(&bot) {
            reviews.remove(name);
        }
    }

    fn allows(&self, bot: BotId, capabilities: &[String], name: &str) -> bool {
        matches!(
            self.reviews.get(&bot).and_then(|reviews| reviews.get(name)),
            Some(Review::Approved)
        ) && capabilities.contains(&plugin_capability(&self.connection))
    }

    pub fn list(&self, bot: BotId, capabilities: &[String]) -> Vec<&str> {
        self.catalog
            .keys()
            .filter(|name| self.allows(bot, capabilities, name))
            .map(String::as_str)
            .collect()
    }

    /// El destino se toma de la política, nunca de los argumentos remotos.
    pub fn invoke<T>(
        &self,
        bot: BotId,
        capabilities: &[String],
        name: &str,
        send: impl FnOnce(&str, &str) -> T,
    ) -> Option<T> {
        self.allows(bot, capabilities, name)
            .then(|| send(&self.connection, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Default)]
    struct Server {
        calls: Vec<(String, String)>,
    }

    impl Server {
        fn call(&mut self, policy: &Policy, bot: BotId, caps: &[String], name: &str) -> bool {
            policy
                .invoke(bot, caps, name, |id, op| {
                    self.calls.push((id.to_owned(), op.to_owned()));
                })
                .is_some()
        }
    }

    fn tool(name: &str) -> (String, Value) {
        (name.into(), json!({"type": "object"}))
    }

    fn approve(policy: &mut Policy, bot: BotId, name: &str) {
        let request = policy.begin_review(bot, name, &tool(name).1).unwrap();
        assert!(policy.record_review(request));
    }

    #[test]
    fn direct_calls_require_both_checks_even_after_listing() {
        let bot = BotId::from_u128(1);
        let other = BotId::from_u128(2);
        let caps = [plugin_capability("office")];
        let mut server = Server::default();
        let mut policy = Policy::default();
        policy.refresh([tool("search")]);
        assert!(
            policy
                .begin_review(bot, "search", &tool("search").1)
                .is_none()
        );
        assert!(policy.list(bot, &caps).is_empty());
        assert!(!server.call(&policy, bot, &caps, "search"));

        let mut office = Policy::new("office".into());
        office.refresh([tool("search"), tool("draft"), tool("send")]);
        assert!(office.list(bot, &caps).is_empty());
        approve(&mut office, bot, "search");
        assert_eq!(office.list(bot, &caps), ["search"]);
        for name in ["draft", "send", "unknown"] {
            assert!(!server.call(&office, bot, &caps, name));
        }
        assert!(office.list(other, &caps).is_empty());
        assert!(!server.call(&office, other, &caps, "search"));
        assert!(office.list(bot, &[]).is_empty());
        assert!(!server.call(&office, bot, &[], "search"));
        office.revoke(bot, "search");
        assert!(office.list(bot, &caps).is_empty());
        assert!(!server.call(&office, bot, &caps, "search"));
        assert!(server.calls.is_empty());
    }

    #[test]
    fn same_name_cannot_cross_connections() {
        let bot = BotId::from_u128(1);
        let caps = [plugin_capability("a"), plugin_capability("b")];
        let mut server = Server::default();
        let mut a = Policy::new("a".into());
        let mut b = Policy::new("b".into());
        a.refresh([tool("search")]);
        b.refresh([tool("search")]);
        approve(&mut a, bot, "search");
        assert!(b.list(bot, &caps).is_empty());
        assert!(!server.call(&b, bot, &caps, "search"));
        assert!(server.calls.is_empty());

        approve(&mut b, bot, "search");
        assert!(b.list(bot, &caps[..1]).is_empty());
        assert!(!server.call(&b, bot, &caps[..1], "search"));
        assert!(server.call(&a, bot, &caps, "search"));
        assert!(server.call(&b, bot, &caps, "search"));
        b.refresh([tool("search"), tool("search")]);
        assert!(b.list(bot, &caps).is_empty());
        assert!(!server.call(&b, bot, &caps, "search"));
        assert_eq!(
            server.calls,
            [("a".into(), "search".into()), ("b".into(), "search".into())]
        );
    }

    #[test]
    fn refresh_preserves_only_unchanged_reviews() {
        let bot = BotId::from_u128(1);
        let caps = [plugin_capability("office")];
        let mut server = Server::default();
        let mut office = Policy::new("office".into());
        office.refresh([tool("search"), tool("draft"), tool("read")]);
        for name in ["search", "draft", "read"] {
            approve(&mut office, bot, name);
        }
        let changed = json!({"type":"object","properties":{"send":{"type":"boolean"}}});
        office.refresh([tool("search"), ("draft".into(), changed), tool("send")]);
        assert!(
            office
                .begin_review(bot, "draft", &tool("draft").1)
                .is_none()
        );
        assert_eq!(office.list(bot, &caps), ["search"]);
        for name in ["draft", "send", "read"] {
            assert!(!server.call(&office, bot, &caps, name));
        }
        office.refresh([tool("search"), tool("draft"), tool("read")]);
        assert_eq!(office.list(bot, &caps), ["search"]);
        assert!(server.calls.is_empty());
        assert!(server.call(&office, bot, &caps, "search"));
    }

    #[test]
    fn late_decisions_cannot_approve_a_new_request() {
        let bot = BotId::from_u128(1);
        let caps = [plugin_capability("office")];
        let mut server = Server::default();
        let mut office = Policy::new("office".into());
        let mut other = Policy::new("other".into());
        let begin = |policy: &mut Policy| {
            policy
                .begin_review(bot, "search", &tool("search").1)
                .unwrap()
        };
        let mut reject = |policy: &mut Policy, stale| {
            assert!(!policy.record_review(stale));
            assert!(policy.list(bot, &caps).is_empty());
            assert!(!server.call(policy, bot, &caps, "search"));
        };
        other.refresh([tool("search")]);
        office.refresh([tool("search")]);
        let changed = begin(&mut office);
        office.refresh([("search".into(), json!({"type":"object","required":["q"]}))]);
        office.refresh([tool("search")]);
        reject(&mut office, changed);
        let removed = begin(&mut office);
        office.refresh([]);
        office.refresh([tool("search")]);
        reject(&mut office, removed);
        let revoked = begin(&mut office);
        office.revoke(bot, "search");
        reject(&mut office, revoked);
        let replaced = begin(&mut office);
        let current = begin(&mut office);
        reject(&mut office, replaced);
        reject(&mut office, begin(&mut other));
        assert!(server.calls.is_empty());
        assert!(office.record_review(current));
        assert_eq!(office.list(bot, &caps), ["search"]);
        assert!(server.call(&office, bot, &caps, "search"));
    }

    #[test]
    fn debug_omits_connection_bot_name_and_schema() {
        let mut policy = Policy::new("office".into());
        policy.refresh([tool("search")]);
        approve(&mut policy, BotId::from_u128(1), "search");
        assert_eq!(format!("{policy:?}"), "Policy { .. }");
        assert_eq!(
            format!("{policy:#?}")
                .split_whitespace()
                .collect::<Vec<_>>(),
            ["Policy", "{", "..", "}"]
        );
    }
}
