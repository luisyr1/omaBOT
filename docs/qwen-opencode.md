# Primer uso de Qwen con OpenCode (#1401)

Esta guía configura un bot con Qwen a través del preset experimental `opencode` de omaBOT. El motor `openai-compat` por sí solo no ofrece herramientas. OpenCode hace de agente ACP y conecta el modelo compatible con OpenAI con las herramientas que omaBOT entrega al bot. Consulta también [Motores ACP y OpenCode](nucleo.md#opencode-modelos-propios-con-herramientas), [herramientas](herramientas.md) y [navegador aislado](navegador.md).

## Configuración

1. Instala OpenCode en el entorno donde se ejecuta el daemon y comprueba que `opencode` se encuentra en el `PATH`. Si el ejecutable tiene otro nombre o ruta, configura `OMABOT_OPENCODE_COMMAND`. `OMABOT_OPENCODE_ENV` permite indicar nombres adicionales de variables de entorno que heredará OpenCode; el preset siempre hereda `OPENCODE_CONFIG`.
2. Crea un fichero de configuración de OpenCode y apunta `OPENCODE_CONFIG` a él en el entorno del daemon. Declara allí el proveedor compatible con OpenAI, su `baseURL` y el identificador de modelo que acepte tu servidor. Ejemplo esquemático con datos ficticios:

```json
{
  "provider": {
    "qwen-local": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Qwen de ejemplo",
      "options": {
        "baseURL": "https://qwen.example.invalid/v1"
      },
      "models": {
        "qwen-demo": {
          "name": "Qwen de ejemplo",
          "modalities": {
            "input": ["text"],
            "output": ["text"]
          }
        }
      }
    }
  },
  "permission": {
    "edit": "ask",
    "bash": "ask",
    "webfetch": "ask"
  }
}
```

   `provider`, `npm`, `options.baseURL`, `models`, `modalities` y `permission` son campos de configuración de OpenCode. `qwen-local` y `qwen-demo` son identificadores ficticios elegidos para el ejemplo, no valores que omaBOT reconozca por sí mismo. Si el proveedor requiere autenticación, configura el mecanismo de credenciales que admita ese proveedor en OpenCode; no pongas una clave literal en este fichero.
3. Si aún no tienes el bot, créalo en **Ajustes → Bots y permisos → Nuevo agente**. En su ficha, elige el motor `opencode` y pon como modelo `qwen-local/qwen-demo` (formato `proveedor/modelo`). omaBOT pasa ese valor a OpenCode al iniciar cada sesión mediante `session/set_config_option` con la opción `model`. Si el identificador no coincide con lo declarado en el fichero, el turno falla; no se selecciona otro modelo automáticamente.
4. Concede al bot solo las capacidades que necesite. El permiso de OpenCode `ask` hace que las ediciones, órdenes de terminal y descargas web soliciten autorización a través de omaBOT. Las lecturas y búsquedas que OpenCode no somete a permiso pueden ocurrir sin esa tarjeta. Mantén `ask` para los tres permisos del ejemplo durante la primera prueba.

Qwen puede no aceptar imágenes. `modalities.input: ["text"]` declara que el modelo solo recibe texto y evita que una captura de `browser_screenshot` rompa el turno. Si el modelo sí tiene visión, declara las modalidades que realmente admite.

## Primer encargo inocuo

Para probar el recorrido sin editar archivos ni ejecutar órdenes, activa en el bot la capacidad `browser` si está disponible y usa un dominio público de documentación permitido por la configuración del navegador. Pide: «Abre la página de documentación pública que te indico, léela con `browser_read` y resume en tres puntos el apartado sobre instalación; no rellenes ni envíes formularios». El bot debería indicar que usa `browser_open` y `browser_read`, devolver un resumen basado en el texto visible y terminar el turno. `browser_read` es de lectura; no debería aparecer una aprobación de envío. Si OpenCode solicita una acción que cambie datos, deniega la tarjeta y revisa la petición antes de continuar.

El navegador requiere su propia configuración de dominios y la capacidad `browser`; el permiso `webfetch` de OpenCode no la sustituye. Consulta [Navegador aislado](navegador.md) para el aislamiento, herramientas disponibles y aprobaciones de formularios. Como alternativa para comprobar solo la conexión ACP, usa un encargo de resumen sobre texto ficticio aportado en el mensaje: no prueba herramientas, pero permite detectar un modelo o proveedor mal configurado.

## Resultado y límites

Un turno correcto muestra actividad de OpenCode, el uso de herramientas cuando el encargo lo requiere y una respuesta final del modelo. Los resultados de herramientas de omaBOT incluyen texto para que OpenCode pueda presentarlos al modelo. El permiso concedido a una acción se aplica mediante la bandeja de omaBOT; denegar una petición puede detener el turno entero de OpenCode.

OpenCode es experimental. La calidad y el soporte de herramientas dependen del modelo y del proveedor. El puente de permisos valida el tipo y el contenido de cada petición; `name` debe corresponder al tipo de herramienta y una orden no puede apuntar fuera del directorio de sesión. Una denegación ACP puede cortar todo el turno. Las capacidades de omaBOT siguen siendo la frontera de acceso: OpenCode no concede por sí mismo memoria, navegador ni otras herramientas.

Nunca incluyas en la configuración ni en ejemplos compartidos claves API, contraseñas, tokens, cookies, códigos de recuperación, datos personales o direcciones privadas. No guardes credenciales en el repositorio. Usa el mecanismo seguro de credenciales del proveedor y valores ficticios al documentar o compartir la configuración.
