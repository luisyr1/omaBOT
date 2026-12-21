# Contrato local preparatorio para OneDrive

`omabot-proto::onedrive` fija un contrato de solo lectura y un doble determinista en
memoria (`InMemoryOneDrive`) para el primer corte de #1353. **No es una integración
real**: no hay cliente de Microsoft Graph, red, OAuth, credenciales, transporte,
herramientas del daemon ni escritura. Cuentas, elementos, selecciones y permisos son
fixtures sintéticas que solo tienen sentido dentro del doble.

## Qué fija el contrato

- **Cuenta y selección explícitas.** Cada operación recibe un `Scope` con la cuenta y
  la selección. La selección pertenece a una sola cuenta y enumera sus raíces; una
  carpeta seleccionada incluye su subárbol y nada fuera de él es accesible (ni el padre
  ni los hermanos de una raíz).
- **Permisos explícitos.** Una selección concede `List`, `Read`, ambos o ninguno. `List`
  hace falta para enumerar (`list_selection`, `list_folder`); `Read`, para leer contenido
  (`read_file`), aunque el archivo esté seleccionado.
- **`Read` sin `List`, con mínimo privilegio.** `open_selected(scope, id)` da la
  referencia opaca de un **archivo que es raíz explícita** de la selección. Exige `Read`,
  no enumera nada ni devuelve metadatos (nombre, tamaño), y no alcanza el subárbol de
  una carpeta seleccionada: para eso hay que listar. Un elemento que no es raíz (aunque
  esté dentro de una carpeta seleccionada), de otra cuenta o inexistente devuelve
  `NotSelected` sin distinguir el motivo; una carpeta raíz devuelve `NotAFile`. El
  identificador que recibe es el que ya conoce quien definió la selección; el doble
  nunca lo devuelve.
- **Referencias opacas.** Los listados y `open_selected` devuelven `ItemRef` del tipo
  `odr-000001`, que no contienen el identificador del proveedor ni la ruta. Cada referencia queda ligada a la
  cuenta y la selección que la emitieron: usarla desde otra cuenta u otra selección, o
  inventarla, devuelve `InvalidReference` sin distinguir el motivo.
- **Rechazo sin efectos.** Todas las comprobaciones (cuenta, selección, permiso,
  referencia, tipo de elemento) se hacen antes de emitir referencias o servir contenido.
  Un rechazo no deja referencias nuevas ni cuenta como lectura. Al registrar una
  selección con una raíz inexistente en su cuenta, no se registra nada.
- **Contenido como dato.** Los bytes leídos son datos no confiables; el contrato no los
  interpreta ni los ejecuta.
- **Depuración redactada.** `DriveItem`, `Selection`, `Scope`, `Entry`, `ItemRef`,
  `FileContent`, `DriveError` y el doble ocultan identificadores, nombres, referencias y contenido en `Debug` normal y
  alternativo, probado con centinelas.
- **Construcción y emisión restringidas.** `DriveItem`, `Selection` y `Scope` tienen campos
  privados: un consumidor externo no puede fabricarlos (`compile_fail` en su documentación).
  Las referencias solo las emite el doble al validar una operación (`issue` es privado),
  y `FileContent` solo se lee por sus métodos (`compile_fail` de `E0616`).
- **Concesión opaca revalidada en cada lectura.** El consumidor usa un `OneDriveClient` y
  concesiones `OneDriveGrant` (sin campos públicos ni `Clone`). Solo las emite
  `OneDriveAuthorizer`, interno del crate (`pub(crate)`), y solo si la selección existe,
  es de esa cuenta y concede hoy la operación; si no, no registra nada. Cada concesión
  queda en el registro de su instancia, ligada a un ámbito (cuenta y selección), a una
  operación (`List` o `Read`) y a un plazo en un reloj lógico, y se puede revocar.
- **Orden de comprobación.** En cada operación del cliente, antes de tocar el doble:
  instancia y registro (`InvalidGrant`, sin distinguir concesión ajena de desconocida),
  revocación (`GrantRevoked`), caducidad (`GrantExpired`) y operación y ámbito
  (`GrantOutOfScope`). Después, el doble vuelve a comprobar cuenta, selección y permiso
  vigentes: retirar un permiso de la selección invalida las concesiones ya emitidas.
  Solo entonces cuenta una consulta (`lookups`). Las pruebas negativas comprueban cero
  consultas, cero lecturas y cero referencias nuevas con concesión ajena, revocada o
  caducada, con operación equivocada y con otra selección o cuenta.
- **Fronteras de la concesión.** `compile_fail` en la documentación del módulo: no se
  puede fabricar un `OneDriveGrant` (`E0451`), nombrar el autorizador (`E0603`), montar
  un `OneDriveClient` sin él (`E0451`) ni clonar una concesión (`E0599`).

## Límites del corte

- No valida la API real de OneDrive ni su semántica (paginación, enlaces compartidos,
  versiones, papelera, límites de tamaño o cuotas). Estas pruebas no acreditan permisos
  reales del proveedor.
- No cubre la autorización humana de cuentas ni la selección interactiva de archivos;
  quedan para diseños posteriores. Este corte no depende de #533.
- No hay escritura, subida, movimiento ni borrado: el contrato es solo lectura.
- Una integración real tendrá que implementar `OneDriveReader` con transporte y
  credenciales revisados aparte, y conservar estas propiedades con sus propias pruebas.
- **Sin cableado.** El autorizador solo lo usan las pruebas: no hay herramienta del
  daemon, autorización humana ni persistencia de concesiones. El `Scope` que recibe el
  cliente también lo entrega el lado de confianza (sus campos son privados); cómo llegan
  ámbito y concesión al consumidor queda para el corte que cablee el daemon.
- **Caducidad con reloj lógico.** El plazo se mide en un contador del doble que avanza el
  autorizador, no con la hora del sistema; un adaptador real tendrá que fijar su propio
  reloj y plazos.
- **Registro en memoria.** Las concesiones revocadas o caducadas no se purgan; basta para
  el doble, no para un proceso de larga duración.
- `OneDriveReader` sigue siendo público como contrato de adaptador, pero recibe un `Scope`
  que un consumidor externo no puede construir: el camino del consumidor es
  `OneDriveClient` con su concesión.
- `DriveError` y `ItemRef` ocultan en `Debug` sus identificadores y referencias; las
  variantes sin carga se muestran tal cual. Así una traza de error no filtra datos.
