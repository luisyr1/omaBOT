//! Contrato local preparatorio para leer archivos y carpetas de Box.
//!
//! `MemoryBoxReader` usa exclusivamente datos sintéticos, sin red ni credenciales.
//! La selección solo se emite dentro del crate, en el límite que recibe
//! autorización explícita; consumidores externos no pueden inventar permisos.
//!
//! ```compile_fail
//! use omabot_proto::box_files::{BoxAccountSelection, BoxPermission};
//! use std::collections::BTreeSet;
//! let _forged = BoxAccountSelection {
//!     account_id: "cuenta".into(),
//!     item_refs: vec![],
//!     permissions: BTreeSet::from([BoxPermission::ContentRead]),
//! };
//! ```
//!
//! ```compile_fail
//! use omabot_proto::box_files::BoxSourceRef;
//! let _provider_id = BoxSourceRef::new("id-del-proveedor");
//! ```

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_READER_NAMESPACE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum BoxPermission {
    MetadataRead,
    ContentRead,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoxItemKind {
    File,
    Folder,
}

/// Identificador opaco del origen; el consumidor debe devolverlo sin interpretarlo.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct BoxSourceRef(String);

impl fmt::Debug for BoxSourceRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BoxSourceRef([redacted])")
    }
}

impl BoxSourceRef {
    fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct BoxItem {
    reference: BoxSourceRef,
    kind: BoxItemKind,
    name: String,
    parent: Option<BoxSourceRef>,
    /// Contenido ficticio para elementos de tipo archivo.
    content: Option<String>,
}

impl fmt::Debug for BoxItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BoxItem")
            .field("reference", &self.reference)
            .field("kind", &self.kind)
            .field("name", &"[redacted]")
            .field("parent", &self.parent)
            .field("content", &self.content.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct BoxAccountSelection {
    account_id: String,
    item_refs: Vec<BoxSourceRef>,
    permissions: BTreeSet<BoxPermission>,
}

impl fmt::Debug for BoxAccountSelection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BoxAccountSelection")
            .field("account_id", &"[redacted]")
            .field("item_refs", &self.item_refs)
            .field("permissions", &self.permissions)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct BoxAccountData {
    account_id: String,
    items: Vec<BoxItem>,
    selection: BoxAccountSelection,
}

impl fmt::Debug for BoxAccountData {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BoxAccountData")
            .field("account_id", &"[redacted]")
            .field("items", &self.items)
            .field("selection", &self.selection)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct BoxItemMetadata {
    reference: BoxSourceRef,
    kind: BoxItemKind,
    name: String,
    parent: Option<BoxSourceRef>,
}

impl fmt::Debug for BoxItemMetadata {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BoxItemMetadata")
            .field("reference", &self.reference)
            .field("kind", &self.kind)
            .field("name", &"[redacted]")
            .field("parent", &self.parent)
            .finish()
    }
}

impl BoxItemMetadata {
    pub fn reference(&self) -> &BoxSourceRef {
        &self.reference
    }
    pub fn kind(&self) -> BoxItemKind {
        self.kind
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn parent(&self) -> Option<&BoxSourceRef> {
        self.parent.as_ref()
    }
}

impl BoxItem {
    pub fn reference(&self) -> &BoxSourceRef {
        &self.reference
    }
    pub fn kind(&self) -> BoxItemKind {
        self.kind
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn parent(&self) -> Option<&BoxSourceRef> {
        self.parent.as_ref()
    }
    pub fn content(&self) -> Option<&str> {
        self.content.as_deref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BoxReadError {
    DuplicateAccount,
    SelectionAccountMismatch,
    DuplicateReference,
    DuplicateSelection,
    MissingFileContent,
    FolderHasContent,
    MissingParent,
    ParentIsNotFolder,
    SelectionOutsideAccount,
    AccountNotSelected,
    ReferenceOutsideSelection,
    PermissionDenied(BoxPermission),
    ReferenceIsNotFile,
}

#[derive(Clone, Debug)]
struct Account {
    items: BTreeMap<BoxSourceRef, BoxItem>,
    selected: BTreeSet<BoxSourceRef>,
    permissions: BTreeSet<BoxPermission>,
}

/// Determinista, aislado por cuenta y restringido a la selección de cada cuenta.
#[derive(Clone, Default)]
pub struct MemoryBoxReader {
    accounts: BTreeMap<String, Account>,
}

impl fmt::Debug for MemoryBoxReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MemoryBoxReader")
            .field("accounts", &"[redacted]")
            .finish()
    }
}

impl MemoryBoxReader {
    /// Valida todos los datos antes de crear el doble.
    pub fn new(accounts: impl IntoIterator<Item = BoxAccountData>) -> Result<Self, BoxReadError> {
        let mut staged = BTreeMap::new();
        let namespace = NEXT_READER_NAMESPACE.fetch_add(1, Ordering::Relaxed);
        let mut next_handle = 1_u64;
        for account in accounts {
            if staged.contains_key(&account.account_id) {
                return Err(BoxReadError::DuplicateAccount);
            }
            if account.selection.account_id != account.account_id {
                return Err(BoxReadError::SelectionAccountMismatch);
            }
            let mut provider_items = BTreeMap::new();
            for item in account.items {
                match (item.kind, item.content.is_some()) {
                    (BoxItemKind::File, false) => return Err(BoxReadError::MissingFileContent),
                    (BoxItemKind::Folder, true) => return Err(BoxReadError::FolderHasContent),
                    _ => {}
                }
                if provider_items
                    .insert(item.reference.clone(), item)
                    .is_some()
                {
                    return Err(BoxReadError::DuplicateReference);
                }
            }
            for item in provider_items.values() {
                if let Some(parent) = &item.parent {
                    let Some(parent_item) = provider_items.get(parent) else {
                        return Err(BoxReadError::MissingParent);
                    };
                    if parent_item.kind != BoxItemKind::Folder {
                        return Err(BoxReadError::ParentIsNotFolder);
                    }
                }
            }
            let selected_count = account.selection.item_refs.len();
            let selected_provider_refs: BTreeSet<_> =
                account.selection.item_refs.into_iter().collect();
            if selected_provider_refs.len() != selected_count {
                return Err(BoxReadError::DuplicateSelection);
            }
            if selected_provider_refs
                .iter()
                .any(|reference| !provider_items.contains_key(reference))
            {
                return Err(BoxReadError::SelectionOutsideAccount);
            }
            let mut issued = BTreeMap::new();
            for provider_ref in provider_items.keys() {
                issued.insert(
                    provider_ref.clone(),
                    BoxSourceRef::new(format!("boxr-{namespace:016x}-{next_handle:016x}")),
                );
                next_handle += 1;
            }
            let items = provider_items
                .into_iter()
                .map(|(provider_ref, mut item)| {
                    item.reference = issued[&provider_ref].clone();
                    item.parent = item.parent.map(|parent| issued[&parent].clone());
                    (item.reference.clone(), item)
                })
                .collect();
            let selected = selected_provider_refs
                .iter()
                .map(|provider_ref| issued[provider_ref].clone())
                .collect();
            staged.insert(
                account.account_id,
                Account {
                    items,
                    selected,
                    permissions: account.selection.permissions,
                },
            );
        }
        Ok(Self { accounts: staged })
    }

    pub fn list(&self, account_id: &str) -> Result<Vec<BoxItemMetadata>, BoxReadError> {
        let account = self.account(account_id)?;
        Self::require_permission(account, BoxPermission::MetadataRead)?;
        account
            .selected
            .iter()
            .map(|reference| {
                account
                    .items
                    .get(reference)
                    .map(Self::metadata)
                    .ok_or(BoxReadError::ReferenceOutsideSelection)
            })
            .collect()
    }

    pub fn get_metadata(
        &self,
        account_id: &str,
        reference: &BoxSourceRef,
    ) -> Result<BoxItemMetadata, BoxReadError> {
        let account = self.account(account_id)?;
        Self::require_permission(account, BoxPermission::MetadataRead)?;
        Ok(Self::metadata(Self::selected_item(account, reference)?))
    }

    pub fn get_file(
        &self,
        account_id: &str,
        reference: &BoxSourceRef,
    ) -> Result<BoxItem, BoxReadError> {
        let account = self.account(account_id)?;
        Self::require_permission(account, BoxPermission::ContentRead)?;
        let item = Self::selected_item(account, reference)?;
        if item.kind != BoxItemKind::File {
            return Err(BoxReadError::ReferenceIsNotFile);
        }
        Ok(item.clone())
    }

    /// Acepta únicamente destinos seleccionados en la cuenta indicada.
    pub fn assert_destination(
        &self,
        account_id: &str,
        reference: &BoxSourceRef,
    ) -> Result<(), BoxReadError> {
        Self::selected_item(self.account(account_id)?, reference).map(|_| ())
    }

    fn account(&self, account_id: &str) -> Result<&Account, BoxReadError> {
        self.accounts
            .get(account_id)
            .ok_or(BoxReadError::AccountNotSelected)
    }

    fn selected_item<'a>(
        account: &'a Account,
        reference: &BoxSourceRef,
    ) -> Result<&'a BoxItem, BoxReadError> {
        if !account.selected.contains(reference) {
            return Err(BoxReadError::ReferenceOutsideSelection);
        }
        account
            .items
            .get(reference)
            .ok_or(BoxReadError::ReferenceOutsideSelection)
    }

    fn require_permission(
        account: &Account,
        permission: BoxPermission,
    ) -> Result<(), BoxReadError> {
        account
            .permissions
            .contains(&permission)
            .then_some(())
            .ok_or(BoxReadError::PermissionDenied(permission))
    }

    fn metadata(item: &BoxItem) -> BoxItemMetadata {
        BoxItemMetadata {
            reference: item.reference.clone(),
            kind: item.kind,
            name: item.name.clone(),
            parent: item.parent.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(value: &str) -> BoxSourceRef {
        BoxSourceRef::new(value)
    }
    fn file(reference_value: &str, parent: Option<&str>, content: &str) -> BoxItem {
        BoxItem {
            reference: reference(reference_value),
            kind: BoxItemKind::File,
            name: format!("{reference_value}.txt"),
            parent: parent.map(reference),
            content: Some(content.into()),
        }
    }
    fn folder(reference_value: &str) -> BoxItem {
        BoxItem {
            reference: reference(reference_value),
            kind: BoxItemKind::Folder,
            name: reference_value.into(),
            parent: None,
            content: None,
        }
    }
    fn account(
        id: &str,
        items: Vec<BoxItem>,
        refs: &[&str],
        permissions: &[BoxPermission],
    ) -> BoxAccountData {
        BoxAccountData {
            account_id: id.into(),
            items,
            selection: BoxAccountSelection {
                account_id: id.into(),
                item_refs: refs.iter().map(|value| reference(value)).collect(),
                permissions: permissions.iter().copied().collect(),
            },
        }
    }

    #[test]
    fn reads_only_selected_items_and_checks_permissions_and_destinations() {
        let reader = MemoryBoxReader::new([account(
            "a",
            vec![
                folder("dir"),
                file("f", Some("dir"), "sintético"),
                file("hidden", None, "oculto"),
            ],
            &["dir", "f"],
            &[BoxPermission::MetadataRead, BoxPermission::ContentRead],
        )])
        .unwrap();
        let file_ref = reader
            .list("a")
            .unwrap()
            .into_iter()
            .find(|item| item.name() == "f.txt")
            .unwrap()
            .reference()
            .clone();
        assert_eq!(
            reader
                .list("a")
                .unwrap()
                .iter()
                .map(|item| item.name())
                .collect::<Vec<_>>(),
            vec!["dir", "f.txt"]
        );
        assert_eq!(
            reader.get_file("a", &file_ref).unwrap().content(),
            Some("sintético")
        );
        let dir_ref = reader
            .list("a")
            .unwrap()
            .into_iter()
            .find(|item| item.name() == "dir")
            .unwrap()
            .reference()
            .clone();
        reader.assert_destination("a", &dir_ref).unwrap();
        assert_eq!(
            reader.get_file("a", &reference("hidden")),
            Err(BoxReadError::ReferenceOutsideSelection)
        );
        assert_eq!(
            reader.assert_destination("a", &reference("hidden")),
            Err(BoxReadError::ReferenceOutsideSelection)
        );
    }

    #[test]
    fn isolates_accounts_even_when_opaque_references_match() {
        let reader = MemoryBoxReader::new([
            account(
                "a",
                vec![file("same", None, "a")],
                &["same"],
                &[BoxPermission::MetadataRead, BoxPermission::ContentRead],
            ),
            account(
                "b",
                vec![file("same", None, "b")],
                &["same"],
                &[BoxPermission::MetadataRead, BoxPermission::ContentRead],
            ),
        ])
        .unwrap();
        let a_ref = reader.list("a").unwrap()[0].reference().clone();
        let b_ref = reader.list("b").unwrap()[0].reference().clone();
        assert_ne!(a_ref, b_ref);
        assert_eq!(reader.get_file("a", &a_ref).unwrap().content(), Some("a"));
        assert_eq!(reader.get_file("b", &b_ref).unwrap().content(), Some("b"));
        assert_eq!(
            reader.get_file("c", &reference("same")),
            Err(BoxReadError::AccountNotSelected)
        );
    }

    #[test]
    fn rejects_references_issued_by_another_reader_with_the_same_account() {
        let data = || {
            account(
                "a",
                vec![file("same", None, "sintético")],
                &["same"],
                &[BoxPermission::MetadataRead, BoxPermission::ContentRead],
            )
        };
        let first = MemoryBoxReader::new([data()]).unwrap();
        let second = MemoryBoxReader::new([data()]).unwrap();
        let first_ref = first.list("a").unwrap()[0].reference().clone();
        let second_ref = second.list("a").unwrap()[0].reference().clone();

        assert_ne!(first_ref, second_ref);
        assert_eq!(
            second.get_file("a", &first_ref),
            Err(BoxReadError::ReferenceOutsideSelection)
        );
        assert_eq!(
            second.get_file("a", &second_ref).unwrap().content(),
            Some("sintético")
        );
    }

    #[test]
    fn denies_missing_permissions_and_rejects_invalid_configuration() {
        let reader = MemoryBoxReader::new([account(
            "a",
            vec![
                file("selected", None, "sintético"),
                file("other", None, "oculto"),
            ],
            &["selected"],
            &[BoxPermission::MetadataRead],
        )])
        .unwrap();
        assert_eq!(
            reader.get_file("a", &reference("selected")),
            Err(BoxReadError::PermissionDenied(BoxPermission::ContentRead))
        );
        assert_eq!(
            reader.get_metadata("a", &reference("other")),
            Err(BoxReadError::ReferenceOutsideSelection)
        );
        assert!(matches!(
            MemoryBoxReader::new([account(
                "a",
                vec![folder("dir")],
                &["dir", "missing"],
                &[BoxPermission::MetadataRead]
            )]),
            Err(BoxReadError::SelectionOutsideAccount)
        ));
        let mut mismatched = account(
            "a",
            vec![folder("dir")],
            &["dir"],
            &[BoxPermission::MetadataRead],
        );
        mismatched.selection.account_id = "b".into();
        assert!(matches!(
            MemoryBoxReader::new([mismatched]),
            Err(BoxReadError::SelectionAccountMismatch)
        ));
    }

    #[test]
    fn provider_ids_are_not_returned_or_debuggable() {
        let provider_id = "box-provider-id-secret-fixture";
        let account_id = "box-account-secret-fixture";
        let item_name = "box-name-secret-fixture";
        let content = "box-content-secret-fixture";
        let mut synthetic_file = file(provider_id, None, "sintético");
        synthetic_file.name = item_name.into();
        synthetic_file.content = Some(content.into());
        let data = account(
            account_id,
            vec![synthetic_file],
            &[provider_id],
            &[BoxPermission::MetadataRead, BoxPermission::ContentRead],
        );
        let data_debug = format!("{data:?}");
        let reader = MemoryBoxReader::new([data]).unwrap();
        let metadata = reader.list(account_id).unwrap();
        let file = reader
            .get_file(account_id, metadata[0].reference())
            .unwrap();
        let visible = format!(
            "{metadata:?} {file:?} {:?} {reader:?} {data_debug}",
            metadata[0].reference()
        );
        for secret in [provider_id, account_id, item_name, content] {
            assert!(!visible.contains(secret), "se filtró {secret}");
        }
        assert!(visible.contains("BoxSourceRef([redacted])"));
    }
}
