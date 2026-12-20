//! Contrato local de vista previa y actualización de rangos tabulares.
//!
//! Solo valida contrato y lógica local: no comprueba compatibilidad real con Google
//! Sheets o Excel Online ni guarda archivos XLSX.

use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CellAddress {
    pub sheet: String,
    pub row: u32,
    pub column: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CellContent {
    Empty,
    Text(String),
    Number(String),
    Formula(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CellChange {
    pub address: CellAddress,
    pub before: CellContent,
    pub after: CellContent,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RangeBounds {
    pub sheet: String,
    pub first_row: u32,
    pub last_row: u32,
    pub first_column: u32,
    pub last_column: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RangePreview {
    bounds: RangeBounds,
    changes: Vec<CellChange>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateError {
    InvalidBounds,
    OutsideRange(CellAddress),
    ProtectedFormula(CellAddress),
    ConcurrentChange(CellAddress),
    ReadbackMismatch(CellAddress),
    ReadUnavailable(CellAddress),
}

/// Interfaz mínima del contrato; las implementaciones conservan las direcciones.
pub trait RangeStore {
    fn read(&self, address: &CellAddress) -> Option<CellContent>;
    fn write(&mut self, address: &CellAddress, value: CellContent) -> bool;
}

impl RangeBounds {
    fn is_valid(&self) -> bool {
        self.first_row > 0
            && self.first_column > 0
            && self.first_row <= self.last_row
            && self.first_column <= self.last_column
    }

    fn contains(&self, address: &CellAddress) -> bool {
        address.sheet == self.sheet
            && (self.first_row..=self.last_row).contains(&address.row)
            && (self.first_column..=self.last_column).contains(&address.column)
    }
}

impl RangePreview {
    /// Captura valores anteriores por dirección y rechaza fórmulas o ampliaciones.
    pub fn create<S: RangeStore>(
        store: &S,
        bounds: RangeBounds,
        updates: Vec<(CellAddress, CellContent)>,
    ) -> Result<Self, UpdateError> {
        if !bounds.is_valid() {
            return Err(UpdateError::InvalidBounds);
        }
        let mut changes = Vec::with_capacity(updates.len());
        for (address, after) in updates {
            if !bounds.contains(&address) {
                return Err(UpdateError::OutsideRange(address));
            }
            let before = store
                .read(&address)
                .ok_or_else(|| UpdateError::ReadUnavailable(address.clone()))?;
            if matches!(before, CellContent::Formula(_)) {
                return Err(UpdateError::ProtectedFormula(address));
            }
            changes.push(CellChange {
                address,
                before,
                after,
            });
        }
        Ok(Self { bounds, changes })
    }

    pub fn changes(&self) -> &[CellChange] {
        &self.changes
    }

    /// Comprueba todo el snapshot, actualiza por dirección y verifica releyendo.
    pub fn apply<S: RangeStore>(&self, store: &mut S) -> Result<(), UpdateError> {
        for change in &self.changes {
            if !self.bounds.contains(&change.address) {
                return Err(UpdateError::OutsideRange(change.address.clone()));
            }
            let current = store
                .read(&change.address)
                .ok_or_else(|| UpdateError::ReadUnavailable(change.address.clone()))?;
            if current != change.before {
                return Err(UpdateError::ConcurrentChange(change.address.clone()));
            }
        }
        for change in &self.changes {
            if !store.write(&change.address, change.after.clone()) {
                return Err(UpdateError::ReadUnavailable(change.address.clone()));
            }
        }
        for change in &self.changes {
            match store.read(&change.address) {
                Some(actual) if actual == change.after => {}
                Some(_) => return Err(UpdateError::ReadbackMismatch(change.address.clone())),
                None => return Err(UpdateError::ReadUnavailable(change.address.clone())),
            }
        }
        Ok(())
    }
}

/// Doble de pruebas en memoria.
#[derive(Default)]
pub struct MemoryRangeStore {
    cells: BTreeMap<CellAddress, CellContent>,
    corrupt_after_write: Vec<CellAddress>,
}

impl MemoryRangeStore {
    pub fn insert(&mut self, address: CellAddress, content: CellContent) {
        self.cells.insert(address, content);
    }

    pub fn corrupt_after_write(&mut self, address: CellAddress) {
        self.corrupt_after_write.push(address);
    }

    pub fn contents(&self, address: &CellAddress) -> Option<&CellContent> {
        self.cells.get(address)
    }
}

impl RangeStore for MemoryRangeStore {
    fn read(&self, address: &CellAddress) -> Option<CellContent> {
        self.cells.get(address).cloned()
    }

    fn write(&mut self, address: &CellAddress, value: CellContent) -> bool {
        let Some(current) = self.cells.get(address) else {
            return false;
        };
        if matches!(current, CellContent::Formula(_)) {
            return false;
        }
        self.cells.insert(address.clone(), value);
        if self.corrupt_after_write.contains(address) {
            self.cells.insert(
                address.clone(),
                CellContent::Text("resultado inesperado".into()),
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(row: u32, column: u32) -> CellAddress {
        CellAddress {
            sheet: "Datos".into(),
            row,
            column,
        }
    }

    fn bounds() -> RangeBounds {
        RangeBounds {
            sheet: "Datos".into(),
            first_row: 1,
            last_row: 4,
            first_column: 1,
            last_column: 3,
        }
    }

    fn store() -> MemoryRangeStore {
        let mut store = MemoryRangeStore::default();
        store.insert(address(2, 1), CellContent::Text("antes".into()));
        store.insert(address(2, 2), CellContent::Formula("=A2*2".into()));
        store.insert(address(2, 3), CellContent::Text("=texto literal".into()));
        store
    }

    #[test]
    fn conserva_coordenadas_formulas_y_texto_que_empieza_por_igual() {
        let mut store = store();
        let preview = RangePreview::create(
            &store,
            bounds(),
            vec![
                (address(2, 1), CellContent::Text("después".into())),
                (
                    address(2, 3),
                    CellContent::Text("=sigue siendo texto".into()),
                ),
            ],
        )
        .unwrap();
        assert_eq!(
            preview.changes()[0],
            CellChange {
                address: address(2, 1),
                before: CellContent::Text("antes".into()),
                after: CellContent::Text("después".into())
            }
        );
        preview.apply(&mut store).unwrap();
        assert_eq!(
            store.contents(&address(2, 1)),
            Some(&CellContent::Text("después".into()))
        );
        assert_eq!(
            store.contents(&address(2, 2)),
            Some(&CellContent::Formula("=A2*2".into()))
        );
        assert_eq!(
            store.contents(&address(2, 3)),
            Some(&CellContent::Text("=sigue siendo texto".into()))
        );
    }

    #[test]
    fn rechaza_formula_protegida_y_coordenada_fuera_del_rango() {
        let store = store();
        assert_eq!(
            RangePreview::create(
                &store,
                bounds(),
                vec![(address(2, 2), CellContent::Text("x".into()))]
            ),
            Err(UpdateError::ProtectedFormula(address(2, 2)))
        );
        assert_eq!(
            RangePreview::create(
                &store,
                bounds(),
                vec![(address(5, 1), CellContent::Text("x".into()))]
            ),
            Err(UpdateError::OutsideRange(address(5, 1)))
        );
    }

    #[test]
    fn rechaza_limites_no_1_based_o_invertidos_incluso_sin_cambios() {
        let store = store();
        let invalid_bounds = [
            RangeBounds {
                first_row: 0,
                ..bounds()
            },
            RangeBounds {
                first_column: 0,
                ..bounds()
            },
            RangeBounds {
                first_row: 3,
                last_row: 2,
                ..bounds()
            },
            RangeBounds {
                first_column: 3,
                last_column: 2,
                ..bounds()
            },
        ];

        for invalid in invalid_bounds {
            assert_eq!(
                RangePreview::create(&store, invalid, Vec::new()),
                Err(UpdateError::InvalidBounds)
            );
        }
    }

    #[test]
    fn detecta_cambio_concurrente_antes_de_escribir() {
        let mut store = store();
        let preview = RangePreview::create(
            &store,
            bounds(),
            vec![(address(2, 1), CellContent::Text("nuevo".into()))],
        )
        .unwrap();
        store.insert(address(2, 1), CellContent::Text("modificado".into()));
        assert_eq!(
            preview.apply(&mut store),
            Err(UpdateError::ConcurrentChange(address(2, 1)))
        );
        assert_eq!(
            store.contents(&address(2, 1)),
            Some(&CellContent::Text("modificado".into()))
        );
    }

    #[test]
    fn filtro_o_fila_oculta_no_alteran_la_direccion_explicita() {
        let mut store = store();
        // El contrato no recorre filas visibles; la solicitud sigue apuntando a la fila 2.
        let preview = RangePreview::create(
            &store,
            bounds(),
            vec![(address(2, 1), CellContent::Text("actualizado".into()))],
        )
        .unwrap();
        preview.apply(&mut store).unwrap();
        assert_eq!(
            store.contents(&address(2, 1)),
            Some(&CellContent::Text("actualizado".into()))
        );
    }

    #[test]
    fn fallo_de_relectura_verificada_devuelve_alternativa_de_revision_segura() {
        let mut store = store();
        let target = address(2, 1);
        let preview = RangePreview::create(
            &store,
            bounds(),
            vec![(target.clone(), CellContent::Text("nuevo".into()))],
        )
        .unwrap();
        store.corrupt_after_write(target.clone());
        assert_eq!(
            preview.apply(&mut store),
            Err(UpdateError::ReadbackMismatch(target))
        );
        // El consumidor debe detener el flujo y requerir revisión manual ante este error.
    }
}
