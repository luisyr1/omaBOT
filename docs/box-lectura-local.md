# Contrato local de lectura de Box

`crates/omabot-proto/src/box_files.rs` define un contrato preparatorio de lectura de
metadatos y contenido para archivos y carpetas seleccionados explícitamente por
cuenta. Las referencias de origen son opacas. `MemoryBoxReader` es un doble
determinista que comprueba el aislamiento de cuenta y selección, así como los
permisos `metadata:read` y `content:read`; las carpetas solo admiten lectura de
metadatos y pueden servir de destino validado dentro de la selección.

Las pruebas usan datos sintéticos y cubren lectura permitida, permisos ausentes,
cuentas aisladas incluso ante referencias coincidentes, elementos no seleccionados
y validación de configuración. No hay conexión real con Box, OAuth, acceso a
credenciales, transporte, búsqueda remota ni escrituras. Este doble comprueba el
contrato local y no demuestra permisos, seguridad ni comportamiento de la API real.
