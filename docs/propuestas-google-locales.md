# Propuestas locales de Docs y Slides

`apps/desktop/src/lib/google-template-proposals.ts` define un contrato local para
seleccionar una plantilla por ID, revisar sustituciones y reanudar una copia
parcial identificada por operación. El doble en memoria comprueba el contrato;
no se conecta a Google ni representa una autorización externa.

Las pruebas usan plantillas ficticias y verifican nombres homónimos, textos en
cuerpo, tablas, diapositivas y notas, invalidación por cambios concurrentes,
conservación de permisos/modelo de plantilla y reanudación idempotente. Las
marcas de estilo, el orden, la relación de aspecto y las notas se mantienen al
copiar el modelo local.

Este corte no implementa cuentas, OAuth, lectura/selección de archivos,
autorización humana ni escritura real. No prueba permisos de Drive ni
operaciones de proveedor. La integración externa queda bloqueada por las
dependencias humanas #907 (cuentas), #908 (autorización) y #926 (selección y
lectura); conectar Drive en lectura no concede autorización de escritura.
