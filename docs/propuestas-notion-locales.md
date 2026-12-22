# Contrato local preparatorio para Notion

`omabot-proto::notion` fija un contrato pequeño y un doble en memoria para el corte
preparatorio de #941. **No integra un proveedor real**: no hay cliente Notion, red,
OAuth, credenciales, herramientas del daemon ni escritura externa. Sus páginas son
fixtures sintéticas y sus identificadores solo tienen significado dentro del doble.

La llamada de búsqueda recibe fuentes autorizadas con sus páginas seleccionadas y solo
busca títulos. La lectura del contenido es una operación separada, requiere la fuente y
el identificador exacto de página, y devuelve bloques paginados, incluidos los anidados.
Cada bloque leído conserva una cita con espacio, página y bloque. Espacio y página
forman la identidad, por lo que un homónimo de otro espacio no sustituye al autorizado.

Los estados de lectura expresan explícitamente contenido inaccesible, retirado o no
compatible. Si una página desaparece entre llamadas, el doble responde `Withdrawn` sin
devolver texto anterior, reutilizar caché ni buscar una página alternativa. El contenido
de bloques —incluidas frases con apariencia de instrucción— es dato no confiable; el
contrato no lo ejecuta ni lo convierte en una orden.

`proposal_from_commitment` transforma un compromiso sintético ya citado en un borrador
editable `TaskProposal`. Conserva la referencia de espacio, página y bloque. Responsable
y fecha solo se incluyen si su evidencia cita exactamente el mismo bloque; sin evidencia,
con evidencia de otro bloque o con un valor vacío quedan desconocidos (`None`). El título
y el texto citado se copian como datos; incluso texto que parezca una instrucción nunca se
ejecuta. La transformación no escribe en el almacén, no asigna ni publica tareas.

Este corte no cubre #907 ni las garantías humanas de #533. La integración futura deberá
diseñar y verificar esas propiedades por separado; estas pruebas no acreditan permisos
reales ni semántica del proveedor.
