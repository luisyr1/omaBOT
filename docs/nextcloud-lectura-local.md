# Contrato local de lectura de Nextcloud

`omabot-proto::nextcloud` define un contrato preparatorio de solo lectura y un doble
determinista en memoria para archivos y carpetas seleccionados. El consumidor usa
`NextcloudReader`, que solo expone listado y lectura. El lado de autorización usa
`NextcloudAuthorizer` para emitir un `NextcloudGrant` opaco con cuenta, selección y
permisos explícitos. El doble registra cada concesión y la valida en cada llamada;
el consumidor no puede crearla ni ampliar su alcance. Las referencias emitidas quedan
ligadas a esa concesión, a la instancia, a la ruta dentro de la raíz autorizada y al
ETag observado al listar. Leer una referencia tras cambiar el ETag falla y requiere
listar de nuevo. Las rutas sintéticas conservan espacios y caracteres Unicode.

Las pruebas usan únicamente datos sintéticos. Este corte no implementa ni valida la API
real de Nextcloud: no incluye red, OAuth, credenciales, escritura ni persistencia. El
doble comprueba el contrato local, no la integración con un servidor Nextcloud ni el
uso de credenciales. Un identificador de instancia ajeno se rechaza localmente antes
de servir contenido; la prevención de peticiones con credenciales a otro servidor
queda pendiente de un adaptador real.
