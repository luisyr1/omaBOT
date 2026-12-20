# Contrato local preparatorio para Dropbox

`omabotd::dropbox` contiene un contrato de cuentas, permisos de listado y lectura, una
selección explícita de referencias opacas y un doble determinista en memoria con datos
sintéticos. No conecta a Dropbox, no usa red ni credenciales y no añade dependencias.

El límite de autorización sigue el patrón de `omabotd::brevo`: `DropboxAuthorizer` es
interno del crate y es el único que emite concesiones (`DropboxGrant`), opacas y ligadas a
una cuenta, un conjunto de referencias y un permiso (`List` o `Read`). El consumidor solo
recibe un `DropboxClient`, que valida la concesión en cada operación antes de tocar el
doble. El doble no tiene lectura ni listado públicos. Los ejemplos `compile_fail` del
módulo comprueban que un consumidor externo no puede crear el autorizador, fabricar una
concesión, autoemitirla, convertir el doble en cliente ni leer sin concesión.

Las pruebas validan aislamiento entre cuentas (la misma referencia textual en dos cuentas
no cruza), selección explícita, y el rechazo de referencias no seleccionadas, permisos
insuficientes y concesiones ajenas, sin alterar los contenidos ni llegar al doble.

**No se ha validado el API real de Dropbox** ni su OAuth, semántica real de permisos,
transporte o integración. Esas comprobaciones quedan pendientes para un adaptador futuro.
