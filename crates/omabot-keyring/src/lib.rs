//! Enumeración y retirada de metadatos de entradas propias de omaBOT.
//!
//! Nunca lee el valor del secreto. La CLI proporciona la confirmación y decide qué referencias
//! están acreditadas por el perfil antes de llamar a [`delete_entry`].

use std::collections::HashMap;

use secret_service::{EncryptionType, Error, Item, SecretService};

pub const SERVICE: &str = "omabot";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub reference: Option<String>,
    pub target: Option<String>,
    pub collection: String,
    /// Secret Service object path used only to bind confirmation to this exact item.
    pub identity: String,
    /// Whether the daemon's exact lookup rules can select this object.
    pub in_daemon_scope: bool,
}

/// Enumera metadatos de entradas omaBOT y marca las que el daemon puede seleccionar.
pub async fn list_entries() -> Result<Vec<Entry>, Error> {
    let service = SecretService::connect(EncryptionType::Dh).await?;
    let found = service
        .search_items(HashMap::from([("service", SERVICE)]))
        .await?;
    let mut items = found.unlocked;
    items.extend(found.locked);
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let attributes = item.get_attributes().await?;
        let reference = attributes.get("username").cloned();
        let collection = item
            .item_path
            .as_str()
            .rsplit_once('/')
            .map_or_else(String::new, |(parent, _)| parent.to_owned());
        let in_daemon_scope = match reference.as_deref() {
            Some(reference) => {
                daemon_scope_contains(&service, reference, &item.item_path.to_string()).await?
            }
            None => false,
        };
        entries.push(Entry {
            reference,
            target: attributes.get("target").cloned(),
            collection,
            identity: item.item_path.to_string(),
            in_daemon_scope,
        });
    }
    entries.sort_by(|left, right| left.identity.cmp(&right.identity));
    Ok(entries)
}

async fn daemon_scope_contains(
    service: &SecretService<'_>,
    reference: &str,
    identity: &str,
) -> Result<bool, Error> {
    let attrs = HashMap::from([("service", SERVICE), ("username", reference)]);
    let mut target_attrs = attrs.clone();
    target_attrs.insert("target", "default");
    let found = service.search_items(target_attrs).await?;
    let mut items = found.unlocked;
    items.extend(found.locked);
    if items.is_empty() {
        return match service.get_default_collection().await {
            Ok(collection) => {
                let fallback = collection.search_items(attrs).await?;
                Ok(fallback
                    .iter()
                    .any(|item| item.item_path.as_str() == identity))
            }
            Err(Error::NoResult) => Ok(false),
            Err(error) => Err(error),
        };
    }
    Ok(items.iter().any(|item| item.item_path.as_str() == identity))
}

/// Borra el objeto confirmado solo si sigue siendo el objeto que el daemon encontraría.
///
/// `false` significa que el objeto ya no existe o cambió de ámbito.
pub async fn delete_entry(chosen: &Entry) -> Result<bool, Error> {
    if !chosen.in_daemon_scope {
        return Ok(false);
    }
    let Some(reference) = chosen.reference.as_deref() else {
        return Ok(false);
    };
    let service = SecretService::connect(EncryptionType::Dh).await?;
    let attrs = HashMap::from([("service", SERVICE), ("username", reference)]);
    let mut target_attrs = attrs.clone();
    target_attrs.insert("target", "default");
    let found = service.search_items(target_attrs).await?;
    let mut items = found.unlocked;
    items.extend(found.locked);
    if !items.is_empty() {
        return delete_selected(items, chosen).await;
    }
    match service.get_default_collection().await {
        Ok(collection) => {
            let fallback = collection.search_items(attrs).await?;
            delete_selected(fallback, chosen).await
        }
        Err(Error::NoResult) => Ok(false),
        Err(error) => Err(error),
    }
}

async fn delete_selected(items: Vec<Item<'_>>, chosen: &Entry) -> Result<bool, Error> {
    let daemon_match_count = items.len();
    let mut exact = Vec::new();
    for item in items {
        let attributes = item.get_attributes().await?;
        let collection = item
            .item_path
            .as_str()
            .rsplit_once('/')
            .map_or_else(String::new, |(parent, _)| parent.to_owned());
        let current = Entry {
            reference: attributes.get("username").cloned(),
            target: attributes.get("target").cloned(),
            collection,
            identity: item.item_path.to_string(),
            in_daemon_scope: true,
        };
        if same_selected_object(&current, chosen)
            && attributes.get("service").map(String::as_str) == Some(SERVICE)
        {
            exact.push(item);
        }
    }
    if daemon_match_count != 1 || exact.len() != 1 {
        return Ok(false);
    }
    let item = exact
        .pop()
        .ok_or(Error::Crypto("selected item disappeared"))?;
    item.delete().await?;
    Ok(true)
}

fn same_selected_object(current: &Entry, chosen: &Entry) -> bool {
    current.in_daemon_scope
        && chosen.in_daemon_scope
        && current.reference == chosen.reference
        && current.target == chosen.target
        && current.collection == chosen.collection
        && current.identity == chosen.identity
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected() -> Entry {
        Entry {
            reference: Some("ref-ficticia".into()),
            target: Some("default".into()),
            collection: "/org/freedesktop/secrets/collection/default".into(),
            identity: "/org/freedesktop/secrets/collection/default/17".into(),
            in_daemon_scope: true,
        }
    }

    #[test]
    fn confirmation_matches_only_the_same_reference_object_collection_and_target() {
        let chosen = selected();
        assert!(same_selected_object(&selected(), &chosen));

        let mut changed = selected();
        changed.reference = Some("otra-ref".into());
        assert!(!same_selected_object(&changed, &chosen));
        let mut changed = selected();
        changed.identity.push_str("-sustituto");
        assert!(!same_selected_object(&changed, &chosen));
        let mut changed = selected();
        changed.collection.push_str("-otra");
        assert!(!same_selected_object(&changed, &chosen));
        let mut changed = selected();
        changed.target = Some("other".into());
        assert!(!same_selected_object(&changed, &chosen));
        let mut changed = selected();
        changed.in_daemon_scope = false;
        assert!(!same_selected_object(&changed, &chosen));
    }
}
