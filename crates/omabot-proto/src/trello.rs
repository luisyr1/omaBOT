//! Contrato local de lectura de Trello y doble determinista en memoria.
//!
//! La autorización y la emisión de referencias pertenecen a [`InMemoryTrello`]. El lector
//! expone solo operaciones de lectura. Los IDs del proveedor se guardan en el doble y nunca
//! forman parte de sus respuestas.
//!
//! La interfaz pública no permite construir concesiones ni referencias:
//!
//! ```compile_fail
//! let _ = omabot_proto::trello::TrelloGrant(1);
//! ```
//!
//! ```compile_fail
//! let _ = omabot_proto::trello::BoardRef(1);
//! ```
//!
//! ```compile_fail
//! fn consumer(reader: &dyn omabot_proto::trello::TrelloReader) {
//!     reader.authorize("cuenta", [], []);
//! }
//! ```
//!
//! ```compile_fail
//! let (authorizer, _reader) = omabot_proto::trello::InMemoryTrelloAuthorizer::new();
//! let _grant = authorizer.authorize("cuenta", [], []);
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(test)]
static NEXT_ISSUER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Token {
    issuer: u64,
    sequence: u64,
}

/// Concesión opaca emitida por el lado que autoriza la lectura.
#[derive(Clone, PartialEq, Eq)]
pub struct TrelloGrant(Token);

impl fmt::Debug for TrelloGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TrelloGrant([oculta])")
    }
}

/// Referencia opaca a un tablero emitida por el lector bajo una concesión válida.
#[derive(Clone, PartialEq, Eq)]
pub struct BoardRef(Token);

impl fmt::Debug for BoardRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BoardRef([oculta])")
    }
}

/// Referencia opaca a una lista emitida por el lector bajo una concesión válida.
#[derive(Clone, PartialEq, Eq)]
pub struct ListRef(Token);

impl fmt::Debug for ListRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ListRef([oculta])")
    }
}

/// Referencia opaca a una tarjeta emitida por el lector bajo una concesión válida.
#[derive(Clone, PartialEq, Eq)]
pub struct CardRef(Token);

impl fmt::Debug for CardRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CardRef([oculta])")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Permission {
    Boards,
    Lists,
    Cards,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    InvalidGrant,
    PermissionDenied,
    InvalidReference,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Board {
    pub name: String,
    pub reference: BoardRef,
}

impl fmt::Debug for Board {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Board")
            .field("name", &"[oculto]")
            .field("reference", &self.reference)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct List {
    pub name: String,
    pub reference: ListRef,
}

impl fmt::Debug for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("List")
            .field("name", &"[oculto]")
            .field("reference", &self.reference)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub description: Option<String>,
    pub reference: CardRef,
}

impl fmt::Debug for Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Card")
            .field("name", &"[oculto]")
            .field(
                "description",
                &self.description.as_ref().map(|_| "[oculto]"),
            )
            .field("reference", &self.reference)
            .finish()
    }
}

/// Interfaz de consumo: el consumidor recibe únicamente estas operaciones de lectura.
pub trait TrelloReader: Send + Sync {
    fn boards(&self, grant: &TrelloGrant) -> Result<Vec<Board>, ReadError>;
    fn lists(&self, grant: &TrelloGrant, board: &BoardRef) -> Result<Vec<List>, ReadError>;
    fn cards(&self, grant: &TrelloGrant, list: &ListRef) -> Result<Vec<Card>, ReadError>;
    fn card(&self, grant: &TrelloGrant, card: &CardRef) -> Result<Card, ReadError>;
}

#[derive(Clone, PartialEq, Eq)]
pub struct FixtureCard {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FixtureList {
    pub id: String,
    pub name: String,
    pub cards: Vec<FixtureCard>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FixtureBoard {
    pub id: String,
    pub account: String,
    pub name: String,
    pub lists: Vec<FixtureList>,
}

#[derive(Clone, PartialEq, Eq)]
struct ReferenceRecord {
    grant: Token,
    provider_id: String,
    parent_id: Option<String>,
}

struct State {
    issuer: u64,
    next_token: u64,
    boards: BTreeMap<String, FixtureBoard>,
    grants: BTreeMap<Token, GrantRecord>,
    board_refs: BTreeMap<Token, ReferenceRecord>,
    list_refs: BTreeMap<Token, ReferenceRecord>,
    card_refs: BTreeMap<Token, ReferenceRecord>,
}

#[derive(Clone)]
struct GrantRecord {
    account: String,
    selected_boards: BTreeSet<String>,
    permissions: BTreeSet<Permission>,
}

/// Cargador del fixture y emisor de concesiones. Debe permanecer en el lado autorizado.
#[derive(Clone)]
#[cfg(test)]
pub(crate) struct InMemoryTrelloAuthorizer(Arc<Mutex<State>>);

/// Vista de solo lectura que se entrega al consumidor.
#[derive(Clone)]
pub struct InMemoryTrelloReader(Arc<Mutex<State>>);

#[cfg(test)]
impl fmt::Debug for InMemoryTrelloAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InMemoryTrelloAuthorizer([datos ocultos])")
    }
}

impl fmt::Debug for InMemoryTrelloReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InMemoryTrelloReader([datos ocultos])")
    }
}

#[cfg(test)]
impl InMemoryTrelloAuthorizer {
    /// Crea un autorizador y un consumidor de solo lectura sobre el mismo doble.
    pub(crate) fn new() -> (Self, InMemoryTrelloReader) {
        let state = Arc::new(Mutex::new(State {
            issuer: NEXT_ISSUER.fetch_add(1, Ordering::Relaxed),
            next_token: 1,
            boards: BTreeMap::new(),
            grants: BTreeMap::new(),
            board_refs: BTreeMap::new(),
            list_refs: BTreeMap::new(),
            card_refs: BTreeMap::new(),
        }));
        (Self(state.clone()), InMemoryTrelloReader(state))
    }

    /// Añade datos sintéticos al fixture autorizado; los IDs quedan dentro del doble.
    pub(crate) fn insert_board(&self, board: FixtureBoard) {
        self.0
            .lock()
            .expect("mutex en memoria")
            .boards
            .insert(board.id.clone(), board);
    }

    /// Emite una concesión registrada para una cuenta, selección exacta y permisos.
    pub(crate) fn authorize(
        &self,
        account: impl Into<String>,
        selected_boards: impl IntoIterator<Item = String>,
        permissions: impl IntoIterator<Item = Permission>,
    ) -> TrelloGrant {
        let mut state = self.0.lock().expect("mutex en memoria");
        let token = allocate_token(&mut state);
        state.grants.insert(
            token,
            GrantRecord {
                account: account.into(),
                selected_boards: selected_boards.into_iter().collect(),
                permissions: permissions.into_iter().collect(),
            },
        );
        TrelloGrant(token)
    }
}

impl TrelloReader for InMemoryTrelloReader {
    fn boards(&self, grant: &TrelloGrant) -> Result<Vec<Board>, ReadError> {
        let mut state = self.0.lock().expect("mutex en memoria");
        let record = valid_grant(&state, grant)?;
        require(record, Permission::Boards)?;
        let account = record.account.clone();
        let ids: Vec<_> = record.selected_boards.iter().cloned().collect();
        let mut result = Vec::new();
        for id in ids {
            if let Some(board) = state.boards.get(&id).filter(|b| b.account == account) {
                let name = board.name.clone();
                let token = allocate_token(&mut state);
                state.board_refs.insert(
                    token,
                    ReferenceRecord {
                        grant: grant.0,
                        provider_id: id,
                        parent_id: None,
                    },
                );
                result.push(Board {
                    name,
                    reference: BoardRef(token),
                });
            }
        }
        Ok(result)
    }

    fn lists(&self, grant: &TrelloGrant, board: &BoardRef) -> Result<Vec<List>, ReadError> {
        let mut state = self.0.lock().expect("mutex en memoria");
        let auth = valid_grant(&state, grant)?;
        require(auth, Permission::Lists)?;
        let reference = state
            .board_refs
            .get(&board.0)
            .cloned()
            .filter(|r| r.grant == grant.0)
            .ok_or(ReadError::InvalidReference)?;
        if !auth.selected_boards.contains(&reference.provider_id)
            || state
                .boards
                .get(&reference.provider_id)
                .is_none_or(|b| b.account != auth.account)
        {
            return Err(ReadError::InvalidReference);
        }
        let source = state
            .boards
            .get(&reference.provider_id)
            .ok_or(ReadError::InvalidReference)?
            .lists
            .clone();
        let mut result = Vec::new();
        for list in source {
            let token = allocate_token(&mut state);
            state.list_refs.insert(
                token,
                ReferenceRecord {
                    grant: grant.0,
                    provider_id: list.id,
                    parent_id: Some(reference.provider_id.clone()),
                },
            );
            result.push(List {
                name: list.name,
                reference: ListRef(token),
            });
        }
        Ok(result)
    }

    fn cards(&self, grant: &TrelloGrant, list: &ListRef) -> Result<Vec<Card>, ReadError> {
        let mut state = self.0.lock().expect("mutex en memoria");
        let auth = valid_grant(&state, grant)?;
        require(auth, Permission::Cards)?;
        let reference = state
            .list_refs
            .get(&list.0)
            .cloned()
            .filter(|r| r.grant == grant.0)
            .ok_or(ReadError::InvalidReference)?;
        let board_id = reference
            .parent_id
            .as_deref()
            .ok_or(ReadError::InvalidReference)?;
        if !auth.selected_boards.contains(board_id)
            || state
                .boards
                .get(board_id)
                .is_none_or(|b| b.account != auth.account)
        {
            return Err(ReadError::InvalidReference);
        }
        let cards = state
            .boards
            .get(board_id)
            .and_then(|b| b.lists.iter().find(|l| l.id == reference.provider_id))
            .ok_or(ReadError::InvalidReference)?
            .cards
            .clone();
        let mut result = Vec::new();
        for item in cards {
            let token = allocate_token(&mut state);
            state.card_refs.insert(
                token,
                ReferenceRecord {
                    grant: grant.0,
                    provider_id: item.id,
                    parent_id: Some(reference.provider_id.clone()),
                },
            );
            result.push(Card {
                name: item.name,
                description: item.description,
                reference: CardRef(token),
            });
        }
        Ok(result)
    }

    fn card(&self, grant: &TrelloGrant, card: &CardRef) -> Result<Card, ReadError> {
        let state = self.0.lock().expect("mutex en memoria");
        let auth = valid_grant(&state, grant)?;
        require(auth, Permission::Cards)?;
        let reference = state
            .card_refs
            .get(&card.0)
            .cloned()
            .filter(|r| r.grant == grant.0)
            .ok_or(ReadError::InvalidReference)?;
        let list_id = reference
            .parent_id
            .as_deref()
            .ok_or(ReadError::InvalidReference)?;
        let found = auth
            .selected_boards
            .iter()
            .filter_map(|id| state.boards.get(id).filter(|b| b.account == auth.account))
            .flat_map(|b| &b.lists)
            .find(|l| l.id == list_id)
            .and_then(|l| l.cards.iter().find(|c| c.id == reference.provider_id))
            .ok_or(ReadError::InvalidReference)?;
        Ok(Card {
            name: found.name.clone(),
            description: found.description.clone(),
            reference: card.clone(),
        })
    }
}

fn allocate_token(state: &mut State) -> Token {
    let token = Token {
        issuer: state.issuer,
        sequence: state.next_token,
    };
    state.next_token = state.next_token.wrapping_add(1).max(1);
    token
}

fn valid_grant<'a>(state: &'a State, grant: &TrelloGrant) -> Result<&'a GrantRecord, ReadError> {
    if grant.0.issuer != state.issuer {
        return Err(ReadError::InvalidGrant);
    }
    state.grants.get(&grant.0).ok_or(ReadError::InvalidGrant)
}

fn require(record: &GrantRecord, permission: Permission) -> Result<(), ReadError> {
    if record.permissions.contains(&permission) {
        Ok(())
    } else {
        Err(ReadError::PermissionDenied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(account: &str, board_id: &str, list_id: &str, card_id: &str) -> FixtureBoard {
        FixtureBoard {
            id: board_id.into(),
            account: account.into(),
            name: "board-name-sentinel".into(),
            lists: vec![FixtureList {
                id: list_id.into(),
                name: "list-name-sentinel".into(),
                cards: vec![FixtureCard {
                    id: card_id.into(),
                    name: "card-name-sentinel".into(),
                    description: Some("card-description-sentinel".into()),
                }],
            }],
        }
    }

    fn all_permissions() -> [Permission; 3] {
        [Permission::Boards, Permission::Lists, Permission::Cards]
    }

    #[test]
    fn reads_are_scoped_by_grant_account_and_selection() {
        let (auth, db) = InMemoryTrelloAuthorizer::new();
        auth.insert_board(fixture(
            "cuenta-a",
            "board-secret-a",
            "list-secret-a",
            "card-secret-a",
        ));
        auth.insert_board(fixture(
            "cuenta-b",
            "board-secret-b",
            "list-secret-b",
            "card-secret-b",
        ));
        let a = auth.authorize(
            "cuenta-a",
            ["board-secret-a".into(), "board-secret-b".into()],
            all_permissions(),
        );
        let boards = db.boards(&a).unwrap();
        assert_eq!(boards.len(), 1);
        let lists = db.lists(&a, &boards[0].reference).unwrap();
        let cards = db.cards(&a, &lists[0].reference).unwrap();
        assert_eq!(
            db.card(&a, &cards[0].reference).unwrap().name,
            "card-name-sentinel"
        );
        assert_eq!(
            db.lists(
                &a,
                &BoardRef(Token {
                    issuer: a.0.issuer,
                    sequence: 9000,
                }),
            ),
            Err(ReadError::InvalidReference)
        );
    }

    #[test]
    fn every_read_checks_permissions_and_rejects_foreign_grants_and_references() {
        let (auth, db) = InMemoryTrelloAuthorizer::new();
        auth.insert_board(fixture(
            "cuenta",
            "board-secret",
            "list-secret",
            "card-secret",
        ));
        let read = auth.authorize("cuenta", ["board-secret".into()], all_permissions());
        let boards = db.boards(&read).unwrap();
        let lists = db.lists(&read, &boards[0].reference).unwrap();
        let cards = db.cards(&read, &lists[0].reference).unwrap();
        let no_cards = auth.authorize(
            "cuenta",
            ["board-secret".into()],
            [Permission::Boards, Permission::Lists],
        );
        assert_eq!(
            db.cards(&no_cards, &lists[0].reference),
            Err(ReadError::PermissionDenied)
        );
        assert_eq!(
            db.card(&no_cards, &cards[0].reference),
            Err(ReadError::PermissionDenied)
        );
        assert_eq!(
            db.lists(&no_cards, &boards[0].reference),
            Err(ReadError::InvalidReference)
        );
        assert_eq!(
            db.card(
                &InMemoryTrelloAuthorizer::new().0.authorize("otra", [], []),
                &cards[0].reference
            ),
            Err(ReadError::InvalidGrant)
        );
    }

    #[test]
    fn grants_and_references_are_bound_to_the_issuing_instance() {
        let (auth_a, reader_a) = InMemoryTrelloAuthorizer::new();
        let (auth_b, reader_b) = InMemoryTrelloAuthorizer::new();
        auth_a.insert_board(fixture("cuenta", "board-a", "list-a", "card-a"));
        auth_b.insert_board(fixture("cuenta", "board-b", "list-b", "card-b"));

        let grant_a = auth_a.authorize("cuenta", ["board-a".into()], all_permissions());
        let grant_b = auth_b.authorize("cuenta", ["board-b".into()], all_permissions());
        let board_a = reader_a.boards(&grant_a).unwrap().remove(0);
        let board_b = reader_b.boards(&grant_b).unwrap().remove(0);

        assert_eq!(grant_a.0.sequence, grant_b.0.sequence);
        assert_eq!(board_a.reference.0.sequence, board_b.reference.0.sequence);
        assert_eq!(reader_b.boards(&grant_a), Err(ReadError::InvalidGrant));
        assert_eq!(
            reader_b.lists(&grant_b, &board_a.reference),
            Err(ReadError::InvalidReference)
        );
    }

    #[test]
    fn provider_ids_are_absent_from_results_and_debug() {
        let (auth, db) = InMemoryTrelloAuthorizer::new();
        auth.insert_board(fixture(
            "account-id-secret",
            "board-id-secret",
            "list-id-secret",
            "card-id-secret",
        ));
        let grant = auth.authorize(
            "account-id-secret",
            ["board-id-secret".into()],
            all_permissions(),
        );
        let boards = db.boards(&grant).unwrap();
        let lists = db.lists(&grant, &boards[0].reference).unwrap();
        let cards = db.cards(&grant, &lists[0].reference).unwrap();
        let rendered = format!(
            "{boards:?} {lists:?} {cards:?} {grant:?} {db:?} {:?} {boards:#?} {lists:#?} {cards:#?}",
            cards[0].reference
        );
        for secret in [
            "account-id-secret",
            "board-id-secret",
            "list-id-secret",
            "card-id-secret",
            "board-name-sentinel",
            "list-name-sentinel",
            "card-name-sentinel",
            "card-description-sentinel",
        ] {
            assert!(!rendered.contains(secret));
        }
        assert_eq!(
            db.boards(&grant)
                .unwrap()
                .iter()
                .map(|b| &b.name)
                .collect::<Vec<_>>(),
            boards.iter().map(|b| &b.name).collect::<Vec<_>>()
        );
    }
}
