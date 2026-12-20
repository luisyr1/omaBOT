use omabotd::clickup::{ClickUpGrant, ClickUpReader};

#[test]
fn external_consumer_surface_only_accepts_an_issued_grant() {
    fn consume(reader: &dyn ClickUpReader, grant: &ClickUpGrant) {
        let _ = reader.projects(grant);
    }

    // Esta prueba externa compila la interfaz disponible: el doble y las
    // operaciones para poblarlo, cambiar permisos o emitir grants son privados.
    let _consumer: fn(&dyn ClickUpReader, &ClickUpGrant) = consume;
}
