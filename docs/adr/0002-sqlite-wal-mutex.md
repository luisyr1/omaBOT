# ADR 0002: SQLite en WAL con un mutex síncrono

- Estado: aceptada
- Fecha de registro: 2026-12-03

## Contexto

La persistencia es local y debe sobrevivir al reinicio sin desplegar otra base de
datos. La mayoría de operaciones del daemon son lecturas o escrituras cortas.

## Decisión

Usamos SQLite local mediante `rusqlite`, con modo WAL, claves foráneas activas y
migraciones controladas por versión. En producción, el `Hub` serializa el acceso
a su `Store` mediante un `std::sync::Mutex`. Mantiene cortas las secciones
críticas y no retiene el candado durante E/S de red o esperas asíncronas.
El log guarda eventos persistentes, no cada fragmento de texto en streaming.
`emit` guarda el evento y lo difunde con el store bloqueado: el orden del bus
es el de `seq` y la reanudación no tiene carreras. Las migraciones van
numeradas en `crates/omabot-store/migrations/` y nunca se edita una publicada.

## Consecuencias

Simplifica instalación y transacciones. WAL permite avanzar a lectores y
escritor en conexiones SQLite distintas, pero el mutex del daemon serializa sus
propias consultas. Una operación larga puede retrasar otros accesos: si aparecen
contención o consultas costosas, medir y revisar el modelo. Una copia debe
respetar el diario activo o usar un mecanismo de copia coherente de SQLite.

## Evidencia

- [Apertura, WAL y consultas](../../crates/omabot-store/src/lib.rs).
- [Migraciones](../../crates/omabot-store/src/migrations.rs).
- [Estado protegido del Hub](../../crates/omabotd/src/hub.rs).
