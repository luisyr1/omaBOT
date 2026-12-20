# Contrato local de Calendly

`omabotd::calendly` define una lectura local de tipos de cita y reservas con datos
sintéticos y un doble determinista `MemoryCalendly`. El contrato **solo lee y produce
borradores de texto local**: no reserva, cancela ni envía mensajes. No hay integración
real con Calendly: ni API, ni red, ni OAuth, ni credenciales. Los campos de plan, permisos
y semántica son sintéticos y no garantizan interoperabilidad con el servicio real.

## Frontera de autorización (regla común de Brevo, #1412)

- `CalendlyAuthorizer` es interno del crate (`pub(crate)`) y es lo único que emite
  concesiones (`CalendlyGrant`). El consumidor externo no lo puede nombrar, crear ni
  pedirle concesiones, así que no puede autoemitirse. Cada concesión es opaca, queda
  registrada en la instancia que la emitió y va ligada a una cuenta y una operación.
- `CalendlyGrant` es público pero no construible desde fuera: sus campos son privados y no
  hay constructor ni `Default`. No implementa `Clone` ni serialización.
- `CalendlyCatalog` es lo que recibe el consumidor. Solo lo entrega el autorizador (no
  tiene `Default`), no emite concesiones y exige y **revalida** la concesión registrada
  (instancia, cuenta, operación y estado de la cuenta en el doble) en cada `suggest`,
  `create_draft` y `reconcile`, antes de tocar el doble. Una lectura o escritura sin
  concesión, con otra cuenta, otra operación o una cuenta ya revocada/caducada se rechaza
  sin llegar al doble.
- `MemoryCalendly` es el doble: solo se siembra dentro del crate, del lado de confianza y
  antes de entregar el catálogo (`add_account`, `add_event_type` y `add_event` son
  `pub(crate)`). El catálogo no expone ninguna mutación, así que nadie puede reactivar una
  cuenta revocada ni inyectar tipos de cita o eventos tras entregarlo. El doble no expone
  lecturas públicas ni se puede convertir en catálogo desde fuera del crate.

## Referencias opacas y `Debug` redactado

La identidad (`AccountRef`) y las referencias (`EventRef`, `BookingRef`) son opacas. El
`Debug` de los tipos con datos sensibles —cuenta, plan, organizador, equipo, marca, nombre,
enlace, identificador de reserva y el propio doble y catálogo— queda redactado. Una prueba
centinela (`debug_redacts_sentinel_values_from_sensitive_types`) verifica que ningún `Debug`
de un tipo sensible filtre el valor sembrado.

## Verificación

Los doctests `compile_fail` del módulo comprueban, desde un consumidor externo, que no se
puede: construir el autorizador, autoemitirse una concesión, emitir concesiones desde el
catálogo, fabricar una concesión, fabricar una selección, leer el doble por ruta directa,
leer o escribir sin concesión, montar un catálogo sin el autorizador ni invocar una
operación de reserva inexistente. Cada uno falla al compilarse por la causa esperada.

**No se ha validado el API real de Calendly** ni su OAuth, semántica real de permisos,
transporte o integración. Esas comprobaciones quedan pendientes para un adaptador futuro.
