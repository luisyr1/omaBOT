# Verificación manual de idioma

## Ajustes → General → Apariencia

1. Abre omaBOT con el idioma del sistema en inglés y selecciona **Automático (idioma del sistema)** en el selector **Interface language**. Si había otra preferencia guardada, cambia el selector a Automático primero.
2. Comprueba que el título es **Appearance**, el texto explica que el tema se guarda en este cliente, y los controles muestran **Interface language** y **Theme**.
3. Abre **Theme** y comprueba las opciones **Night**, **Graphite** y **Warm** (y **Omarchy** si está disponible). Comprueba también el rótulo **Font licenses:** y los enlaces Nunito, Inter, Space Grotesk y JetBrains Mono.
4. Cambia el idioma del sistema a español, recarga la ventana y comprueba que Automático muestra **Apariencia**, **Idioma de la interfaz**, **Piel**, **Noche**, **Grafito**, **Cálido** y **Licencias de las fuentes:**.
5. Selecciona **English** y comprueba que la pantalla cambia inmediatamente a los textos ingleses del paso 2, sin recargar. Recarga y comprueba que English permanece seleccionado.
6. Selecciona **Español**, recarga y comprueba que Español permanece seleccionado y los textos siguen en español.

## Mensaje de error de arranque

1. Abre la app web local sin el token de sesión en el fragmento de la URL; esa ruta de inicio muestra el estado de error sin usar datos de usuario.
2. Con el idioma efectivo en inglés, comprueba: **“omaBOT could not open. Reopen the link shown by «omabot web».”**
3. Cambia el selector a Español y repite la apertura sin token. Comprueba: **“No se pudo abrir omaBOT. Abre de nuevo el enlace que muestra «omabot web».”**

Las capturas para la revisión se toman de Apariencia en los pasos 2 y 4 y del estado de error en los pasos 2 y 3. Usa únicamente el entorno ficticio/local y recorta cualquier dato ajeno a la pantalla verificada.
