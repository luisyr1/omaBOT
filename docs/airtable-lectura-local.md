# Contrato local de lectura y propuestas Airtable

`crates/omabot-proto/src/airtable.rs` define un contrato preparatorio local para
leer páginas de filas de una cuenta, base, tabla, vista y conjunto de columnas
seleccionados, y proponer cambios por referencia opaca estable. `AirtableReader`
solo ofrece lectura. `AirtableAuthorizer` emite grants opacos ligados a una
instancia del doble, cuenta, selección y permisos; cada lectura y propuesta los
valida. Las propuestas solo aceptan columnas seleccionadas. La huella cubre los
campos seleccionados y diferencia campo ausente de un valor vacío. Si esa huella
cambia desde la lectura, se devuelve conflicto sin aplicar ninguna parte del cambio.

`MemoryAirtable` es un doble determinista sin conexión de red. Las pruebas Rust
incluyen un consumidor externo del crate y usan
filas sintéticas y cubren paginación, campos omitidos, listas enlazadas, campos
calculados, aislamiento, referencias inválidas, permisos y cambios concurrentes.
Los IDs internos de filas no aparecen en respuestas; los grants y referencias
tienen campos privados y su representación de depuración está redactada. Los
consumidores no pueden construir grants ni referencias válidas directamente.

Este corte no implementa API de Airtable, cuentas reales, credenciales, fórmulas,
escritura externa ni transacciones del proveedor. El control optimista detecta
cambios en los campos seleccionados observados al comparar la propuesta en el
doble; una integración real deberá enviar una escritura condicional cuando el
proveedor lo soporte o volver a leer inmediatamente antes de escribir. Una
lectura seguida de escritura sin condición atómica aún deja una ventana de carrera.
La paginación es un cursor por desplazamiento del doble; no define semántica real
de cursores ni garantiza una instantánea entre páginas.
