# Contrato local de lectura de Google Drive

`apps/desktop/src/lib/google-drive-local.ts` define un contrato preparatorio
para leer metadatos y contenido de archivos seleccionados por cuenta. La selección
declara permisos de lectura explícitos y conserva referencias de origen opacas.
`MemoryGoogleDriveReader` es un doble determinista: solo enumera o devuelve
archivos que pertenecen a la selección de esa cuenta y rechaza cuentas, referencias
y destinos fuera de ella.

Las pruebas usan datos sintéticos y comprueban aislamiento entre cuentas, lectura
limitada por permisos y rechazo de referencias no seleccionadas. Este corte no
incluye OAuth, credenciales, transporte, llamadas a Google, escritura ni validación
de permisos o comportamiento reales de Drive. El doble verifica el contrato local;
no demuestra integración con el proveedor.
