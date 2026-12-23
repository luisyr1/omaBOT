// Solo en la galería. La app y el daemon simulado tienen que compartir el mismo día,
// aunque el equipo pase de medianoche entre el envío y la entrega (#1250).
// Tomamos una fecha local sin cambio de hora, después del inicio del encargo (01:00).
// El tiempo sigue avanzando para los reintentos, avisos y dobles pulsaciones.
export {};

const start = new Date(2026, 1, 18, 1, 3).getTime();
const startedAt = performance.now();
const now = () => start + Math.floor(performance.now() - startedAt);

window.Date = new Proxy(Date, {
  get(target, key, receiver) {
    return key === 'now' ? now : Reflect.get(target, key, receiver);
  },
  construct(target, args, newTarget) {
    return Reflect.construct(target, args.length ? args : [now()], newTarget);
  },
  apply(target) {
    return new target(now()).toString();
  },
});
