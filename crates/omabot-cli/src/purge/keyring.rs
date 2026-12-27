use std::collections::{BTreeMap, HashMap};
use std::path::Path;
#[cfg(not(test))]
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use super::Res;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub reference: Option<String>,
    pub target: Option<String>,
    pub collection: Option<String>,
    pub identity: Option<String>,
    pub in_daemon_scope: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ownership {
    Profile(String),
    Ambiguous(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedEntry {
    pub entry: Entry,
    pub ownership: Ownership,
}

pub(crate) trait Keyring {
    fn list(&mut self) -> Res<Vec<Entry>>;
    fn delete(&mut self, entry: &Entry) -> Res<()>;
}

#[cfg(not(test))]
pub(crate) struct SystemKeyring;

#[cfg(test)]
pub(crate) struct EmptyKeyring;

#[cfg(test)]
impl Keyring for EmptyKeyring {
    fn list(&mut self) -> Res<Vec<Entry>> {
        Ok(Vec::new())
    }

    fn delete(&mut self, _entry: &Entry) -> Res<()> {
        Ok(())
    }
}

#[cfg(not(test))]
impl Keyring for SystemKeyring {
    fn list(&mut self) -> Res<Vec<Entry>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "no se pudo iniciar el acceso al llavero")?;
        runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), omabot_keyring::list_entries()).await
            })
            .map_err(
                |_| "se agotó el tiempo al enumerar el llavero; se conservan todas sus entradas",
            )?
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| Entry {
                        reference: entry.reference,
                        target: entry.target,
                        collection: Some(entry.collection),
                        identity: Some(entry.identity),
                        in_daemon_scope: entry.in_daemon_scope,
                    })
                    .collect()
            })
            .map_err(|_| "no se pudo enumerar el llavero; se conservan todas sus entradas".into())
    }

    fn delete(&mut self, entry: &Entry) -> Res<()> {
        let Some(reference) = entry.reference.as_deref() else {
            return Err("la referencia seleccionada no es válida".into());
        };
        let selected = omabot_keyring::Entry {
            reference: Some(reference.to_owned()),
            target: entry.target.clone(),
            collection: entry
                .collection
                .clone()
                .ok_or("falta el ámbito de la credencial seleccionada")?,
            identity: entry
                .identity
                .clone()
                .ok_or("falta la identidad de la credencial seleccionada")?,
            in_daemon_scope: entry.in_daemon_scope,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "no se pudo iniciar el acceso al llavero")?;
        let deleted = runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), omabot_keyring::delete_entry(&selected)).await
            })
            .map_err(|_| "se agotó el tiempo al borrar una credencial; se conservan los datos para reintentar")?
            .map_err(|_| {
                "no se pudo borrar una credencial; se conservan los datos para reintentar"
                    .to_owned()
            })?;
        if deleted {
            Ok(())
        } else {
            Err("la credencial cambió de objeto o ámbito; se conserva; vuelve a revisar la selección".into())
        }
    }
}

pub(crate) fn plan(data: &Path, keyring: &mut dyn Keyring) -> Res<Vec<PlannedEntry>> {
    let entries = keyring.list()?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let owned = profile_references(data)?;
    let mut counts = HashMap::<String, usize>::new();
    for entry in &entries {
        if entry.in_daemon_scope
            && let Some(reference) = entry.reference.as_deref()
        {
            *counts.entry(reference.to_owned()).or_default() += 1;
        }
    }
    let planned = entries
        .into_iter()
        .map(|entry| {
            let ownership = match entry.reference.as_deref() {
                Some(reference)
                    if owned.get(reference).and_then(Option::as_ref).is_some()
                        && entry.in_daemon_scope
                        && counts.get(reference).copied() == Some(1) =>
                {
                    Ownership::Profile(
                        owned
                            .get(reference)
                            .and_then(Option::as_ref)
                            .cloned()
                            .unwrap_or_default(),
                    )
                }
                Some(reference) if owned.contains_key(reference) && !entry.in_daemon_scope => {
                    Ownership::Ambiguous(
                        "el daemon no encuentra esta entrada en la colección o target esperado"
                            .into(),
                    )
                }
                Some(reference) if owned.get(reference).is_some_and(Option::is_none) => {
                    Ownership::Ambiguous(
                        "el perfil no tiene una etiqueta segura y única para identificarla".into(),
                    )
                }
                Some(reference) if owned.contains_key(reference) => {
                    Ownership::Ambiguous("hay más de una entrada con la misma referencia".into())
                }
                Some(_) => {
                    Ownership::Ambiguous("la base del perfil no acredita esta referencia".into())
                }
                None => Ownership::Ambiguous("la entrada no tiene referencia de omaBOT".into()),
            };
            PlannedEntry { entry, ownership }
        })
        .collect::<Vec<_>>();
    let mut labels = HashMap::<String, usize>::new();
    for item in &planned {
        if let Ownership::Profile(label) = &item.ownership {
            *labels.entry(label.clone()).or_default() += 1;
        }
    }
    Ok(planned
        .into_iter()
        .map(|mut item| {
            if let Ownership::Profile(label) = &item.ownership
                && labels.get(label).copied() != Some(1)
            {
                item.ownership =
                    Ownership::Ambiguous("la etiqueta segura se repite en el perfil".into());
            }
            item
        })
        .collect())
}

fn profile_references(data: &Path) -> Res<BTreeMap<String, Option<String>>> {
    let database = data.join("omabot.sqlite");
    let connection = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| {
        "no se pudieron comprobar las referencias del perfil; no se borrará ninguna clave"
            .to_owned()
    })?;
    let mut references = BTreeMap::<String, Vec<Option<String>>>::new();

    if table_exists(&connection, "engine_configs")? {
        let mut statement = connection
            .prepare(
                "SELECT engine_id, secret_ref FROM engine_configs WHERE secret_ref IS NOT NULL",
            )
            .map_err(|_| "no se pudieron leer las referencias del perfil".to_owned())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| "no se pudieron leer las referencias del perfil".to_owned())?;
        for row in rows {
            let (engine, reference) =
                row.map_err(|_| "referencia inválida en el perfil".to_owned())?;
            add_reference(&mut references, reference, engine_label(&engine));
        }
    }

    if table_exists(&connection, "plugins")? {
        let mut statement = connection
            .prepare("SELECT kind, secret_refs FROM plugins")
            .map_err(|_| "no se pudieron leer las referencias del perfil".to_owned())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| "no se pudieron leer las referencias del perfil".to_owned())?;
        for row in rows {
            let (kind, json): (String, String) =
                row.map_err(|_| "referencia inválida en el perfil".to_owned())?;
            let values: HashMap<String, String> = serde_json::from_str(&json)
                .map_err(|_| "no se entienden las referencias de los complementos; no se borrará ninguna clave".to_owned())?;
            for (name, reference) in values {
                let label = match (kind.as_str(), name.as_str()) {
                    ("github", "token") => Some("Complemento GitHub · token".to_owned()),
                    ("gitea", "token") => Some("Complemento Gitea · token".to_owned()),
                    _ => None,
                };
                add_reference(&mut references, reference, label);
            }
        }
    }

    if table_exists(&connection, "bot_secrets")? {
        add_column_references(
            &connection,
            "SELECT secret_ref FROM bot_secrets",
            &mut references,
        )?;
    }
    if table_exists(&connection, "connections")? {
        let mut statement = connection
            .prepare(
                "SELECT provider, credential_ref FROM connections WHERE credential_ref IS NOT NULL",
            )
            .map_err(|_| "no se pudieron leer las referencias del perfil".to_owned())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| "no se pudieron leer las referencias del perfil".to_owned())?;
        for row in rows {
            let (provider, reference) =
                row.map_err(|_| "referencia inválida en el perfil".to_owned())?;
            add_reference(&mut references, reference, connection_label(&provider));
        }
    }
    if table_exists(&connection, "daemon_settings")? {
        let setting: Option<String> = connection
            .query_row(
                "SELECT value FROM daemon_settings WHERE key = 'forge_webhook'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| "no se pudieron leer los ajustes del perfil".to_owned())?;
        if let Some(setting) = setting {
            let json: serde_json::Value = serde_json::from_str(&setting).map_err(|_| {
                "no se entiende la referencia del webhook; no se borrará ninguna clave".to_owned()
            })?;
            if let Some(reference) = json.get("secret_ref").and_then(serde_json::Value::as_str) {
                add_reference(
                    &mut references,
                    reference.to_owned(),
                    Some("Webhook de forja".into()),
                );
            }
        }
    }
    let mut label_counts = HashMap::<String, usize>::new();
    for labels in references.values() {
        for label in labels.iter().flatten() {
            *label_counts.entry(label.clone()).or_default() += 1;
        }
    }
    Ok(references
        .into_iter()
        .map(|(reference, labels)| {
            let label = if labels.len() == 1 {
                labels.into_iter().next().flatten()
            } else {
                None
            };
            let label = label.filter(|label| label_counts.get(label).copied() == Some(1));
            (reference, label)
        })
        .collect())
}

fn table_exists(connection: &Connection, table: &str) -> Res<bool> {
    connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .optional()
        .map(|found| found.is_some())
        .map_err(|_| "no se pudo comprobar el esquema del perfil".into())
}

fn add_column_references(
    connection: &Connection,
    query: &str,
    references: &mut BTreeMap<String, Vec<Option<String>>>,
) -> Res<()> {
    let mut statement = connection
        .prepare(query)
        .map_err(|_| "no se pudieron leer las referencias del perfil".to_owned())?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|_| "no se pudieron leer las referencias del perfil".to_owned())?;
    for row in rows {
        let reference = row.map_err(|_| "referencia inválida en el perfil".to_owned())?;
        add_reference(references, reference, None);
    }
    Ok(())
}

fn add_reference(
    references: &mut BTreeMap<String, Vec<Option<String>>>,
    reference: String,
    label: Option<String>,
) {
    references.entry(reference).or_default().push(label);
}

fn connection_label(provider: &str) -> Option<String> {
    let label = match provider {
        "github" => "Cuenta conectada · GitHub",
        "gitea" => "Cuenta conectada · Gitea",
        "google" => "Cuenta conectada · Google",
        _ => return None,
    };
    Some(label.to_owned())
}

fn engine_label(engine: &str) -> Option<String> {
    let label = match engine {
        "claude" => "Motor Claude",
        "codex" | "codex-app" => "Motor Codex",
        "grok" => "Motor Grok",
        "openai-compat" => "Motor OpenAI compatible",
        "ollama" => "Motor Ollama",
        "hermes" => "Motor Hermes",
        "opencode" => "Motor OpenCode",
        _ => return None,
    };
    Some(label.to_owned())
}
