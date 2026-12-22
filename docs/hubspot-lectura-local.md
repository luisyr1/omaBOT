# Contrato local de lectura para HubSpot

`omabot-proto::hubspot` fija un contrato pequeño de solo lectura y un doble determinista
en memoria (`InMemoryHubspot`) para el primer corte de #1356. **No integra HubSpot**:
no hay cliente, red, OAuth, credenciales, transporte, herramientas del daemon ni
escritura. Empresas y oportunidades son fixtures sintéticas. **La API real de HubSpot
no se ha validado**: estas pruebas no acreditan su semántica, sus permisos ni sus
identificadores.

## Qué cubre

- **Autorización explícita y opaca**: una concesión (`HubspotGrant`) cubre una cuenta,
  un nombre de selección, permisos (`ReadCompanies`, `ReadDeals`) y los identificadores
  de empresas y oportunidades elegidos. La concesión no tiene campos públicos ni se puede
  construir desde fuera: el alcance queda registrado en el doble y se valida en cada
  llamada. **La emisión no es pública**: está reservada a la capa de confianza y, en este
  corte, solo existe en las pruebas del crate (`#[cfg(test)]`), igual que en el contrato
  de Pipedrive. Ni con el tipo concreto `InMemoryHubspot` puede un consumidor emitirse
  una concesión; lo comprueban doctests `compile_fail`. Conectar la emisión al daemon
  queda para un corte posterior. Una concesión
  de otra instancia da `WrongInstance`; una revocada o sustituida (reautorizar la misma
  selección invalida la anterior), `InvalidGrant`. Sin el permiso correspondiente la
  llamada falla con `MissingScope`.
- **Lector sin autorización**: el consumidor usa `HubspotReader`, que lista y lee con
  una concesión recibida pero no puede emitirla.
- **Solo lo seleccionado**: `list_companies` y `list_deals` devuelven únicamente los
  registros elegidos de esa cuenta. Un identificador seleccionado que no existe se
  omite sin error ni pista. La empresa asociada a una oportunidad solo aparece si la
  empresa también está seleccionada y hay permiso para leer empresas.
- **Referencias opacas** (`RecordRef`): las vistas no exponen identificadores del
  proveedor. Cada referencia se liga a la cuenta, la selección y el tipo de registro
  para los que se emitió, y es estable: las mismas llamadas dan las mismas referencias.
- **Aislamiento y rechazos sin efectos**: una referencia de otra cuenta o de otra
  selección da `ForeignReference`; una desconocida, `UnknownReference`; la de otro tipo,
  `WrongKind`; la de un registro que salió de la selección o desapareció,
  `OutOfSelection`. Ningún rechazo emite referencias ni devuelve datos.

- **Diagnósticos redactados**: el `Debug` de concesiones, referencias, vistas y doble
  no muestra cuentas, selecciones, IDs del proveedor, nombres, dominios, etapas ni
  importes. Hay pruebas con valores centinela para los datos de las vistas y sus
  referencias.

Los nombres, dominios y etapas son datos no confiables: el contrato no los interpreta
como instrucciones.

## Qué queda fuera

- Transporte, paginación, límites de cuota y errores reales de HubSpot.
- OAuth, tokens, almacenamiento de credenciales y selección de cuenta por la persona.
- Escritura, búsqueda libre, contactos, actividades y propiedades personalizadas.
- Las garantías humanas de #533: este corte no depende de ellas ni las sustituye.
- **Limitación conocida: no hay emisión fuera de las pruebas.** Con `authorize` y
  `revoke` bajo `#[cfg(test)]`, en un build normal ningún componente puede obtener una
  `HubspotGrant`, así que `HubspotReader` aún no tiene ruta de uso en producción. Es
  deliberado para no abrir la autoemisión. **Seguimiento:** al conectar la capa de
  confianza, definir una frontera de emisión accesible solo a ella (por ejemplo, un
  emisor tras una capacidad), sin devolver `authorize` a la API del consumidor y
  conservando un doctest `compile_fail` que confirme que un consumidor no puede
  autoemitirse una concesión.
