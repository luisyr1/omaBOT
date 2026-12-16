<!-- omabot-prompt: review-rules.pruebas v1 -->
## Reglas de revisión: Pruebas

- Todo arreglo trae un test que falla sin él; toda función nueva, sus casos normales, los límites y los errores.
- Los tests no dependen del reloj, del orden de ejecución, de la red ni de la máquina: reloj inyectado, carpetas temporales, puertos libres y dobles en vez de servicios reales.
- Nada de `sleep` para esperar a que algo pase: espera a la condición, con plazo.
- Un test comprueba el comportamiento, no los detalles internos: si cambia la implementación sin cambiar lo que se ve, el test sigue valiendo.
- Mensajes de aserción que digan qué se esperaba y qué llegó.
- Datos ficticios; nunca tokens que parezcan reales.
- Si algo no se puede probar automáticamente, el PR dice cómo se comprobó a mano.
