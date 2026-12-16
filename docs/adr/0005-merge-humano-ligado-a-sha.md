# ADR 0005: La fusión requiere aprobación humana del SHA

- Estado: aceptada
- Fecha de registro: 2026-12-03

## Contexto

Los bots pueden abrir, revisar y comentar PR. Una revisión en verde deja de
ser suficiente si la rama cambia o si nadie ha autorizado la integración.

## Decisión

Integrar es una decisión humana: la persona fusiona, o un agente integrador
externo al que ella se lo haya delegado de forma explícita. Ningún bot de
omaBOT fusiona ni despliega su propio daemon. Una futura operación mediada por
el daemon debe exigir aprobación explícita de la persona para el repositorio,
número de PR y SHA de cabecera exacto. Si el SHA cambia, la aprobación
anterior no vale. El adaptador incluye el SHA esperado en la petición a la
forja. Las herramientas MCP de los bots no exponen `merge_pull_request` para
ninguna capacidad, y una pregunta de `ask_human` sobre fusionar, empujar a
`main` o reiniciar el daemon nunca se puede «recordar» como concesión. Una
revisión de bot y el CI verde son evidencia para decidir, no autorización.

## Consecuencias

La decisión es segura ante cambios de última hora y evita que un bot se
autointegre. Puede exigir una segunda aprobación después de cada cambio.
El adaptador de forja admite el parámetro; eso no demuestra que ya exista
una UI de aprobación ni que el daemon automatice el merge. Los cambios
en despliegue o al daemon en uso siguen fuera de la aprobación de merge.

## Evidencia

- [Contrato de la forja](../forja.md).
- [SHA esperado en GitHub y Gitea](../../crates/omabot-forge/src/adapter.rs).
- [Límite de herramientas de bots](../../crates/omabotd/src/tools/forge.rs) y
  [prueba de capacidades](../../crates/omabotd/src/tools/permissions.rs).
- [Concesiones que nunca se recuerdan](../../crates/omabotd/src/hub/approvals.rs).
- [Límites para agentes](../../AGENTS.md#límites).
- [ADR 0007](0007-autorizacion-humana-no-es-uid.md): cómo se autentica a la persona que aprueba.
