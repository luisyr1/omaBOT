# Contrato local preparatorio de Salesforce

`omabot-proto::salesforce` define interfaces separadas para autorizar y leer, junto con un doble
determinista en memoria para pruebas. Las concesiones quedan registradas en cada instancia y
se validan en cada lectura; están limitadas a una cuenta, selección y conjunto de permisos.
Las referencias de registros las emite el lector y también están limitadas a su instancia,
cuenta y selección. Sus representaciones `Debug` están redactadas.

Este corte no implementa integración con Salesforce: no realiza llamadas API ni de red, no usa
OAuth ni credenciales y no escribe datos. El doble solo debe construirse con datos sintéticos;
el contrato todavía no autentica usuarios ni reemplaza una política de autorización de producción.
La prueba local de permisos comprueba que tanto listar como leer requieren su permiso explícito;
no demuestra comportamiento frente al servicio real, paginación, cuotas ni fallos de red. Los
tipos actuales no contienen importes; `Debug` oculta los identificadores de cuenta y selección,
las referencias y los campos de registro en formato compacto y alternativo.
