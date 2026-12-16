import assert from 'node:assert/strict';
import { test } from 'node:test';
import { accentOutline, nowLine, petActivity } from '../src/lib/pet.ts';
import type { BotState, DaemonEvent } from '../src/lib/types.ts';

test('Ahora parte de cada estado real y desconectar oculta la actividad', () => {
  const states: Record<BotState, string> = {
    idle: 'En reposo',
    listening: 'Preparando el turno',
    thinking: 'Pensando',
    working: 'Trabajando',
    waiting_approval: 'Espera tu decisión',
    blocked: 'En pausa',
    error: 'El turno falló',
    celebrating: 'Celebrando',
    sleeping: 'Descansando',
    patrolling: 'De ronda',
  };
  for (const [state, label] of Object.entries(states)) {
    assert.equal(nowLine(true, state as BotState), label);
    assert.equal(nowLine(false, state as BotState, 'Editando archivos'), 'Sin conexión');
  }
  for (const state of ['idle', 'waiting_approval', 'blocked', 'error'] as const) {
    assert.equal(nowLine(true, state, 'Editando archivos'), states[state]);
  }
});

test('la actividad traduce herramientas conocidas sin mostrar su detalle', () => {
  const event = {
    type: 'tool_activity', bot_id: 'bot-a', message_id: 'turno-a',
    tool: 'command_execution', detail: '/privado/informe',
  } as const;
  const recognized = petActivity(event);
  assert.deepEqual(recognized, { id: 'bot-a', text: 'Ejecutando una orden' });
  assert.equal(nowLine(true, 'working', recognized?.text), 'Ejecutando una orden');
  for (const tool of ['constructor', '__proto__', 'nombre de herramienta privado']) {
    assert.deepEqual(petActivity({ ...event, tool }), { id: 'bot-a', text: 'Trabajando' });
  }
});

test('plan y respuesta solo aportan su fase, no su texto', () => {
  const step = { text: 'Nota privada', status: 'in_progress' } as const;
  const plan: DaemonEvent = { type: 'turn_plan', bot_id: 'bot-b', message_id: 'turno-b', steps: [step] };
  assert.deepEqual(petActivity(plan), { id: 'bot-b', text: 'Avanzando en el plan' });
  assert.deepEqual(petActivity({ ...plan, steps: [{ ...step, status: 'completed' }] }), { id: 'bot-b' });
  assert.deepEqual(
    petActivity({ type: 'message_delta', bot_id: 'bot-b', message_id: 'turno-b', channel_id: 'canal', delta: step.text }),
    { id: 'bot-b', text: 'Escribiendo una respuesta' },
  );
});

test('fin, cancelación, cambio de estado y borrado descartan la actividad anterior', () => {
  const turn = { bot_id: 'bot-a', message_id: 'turno-a', channel_id: 'canal' };
  const events: DaemonEvent[] = [
    { type: 'message_done', ...turn, text: 'Detalle omitido' },
    { type: 'turn_cancelled', ...turn, text: 'Detalle omitido' },
    { type: 'bot_state_changed', bot_id: turn.bot_id, state: 'thinking' },
    { type: 'bot_deleted', bot_id: turn.bot_id },
  ];
  for (const event of events) assert.deepEqual(petActivity(event), { id: turn.bot_id });
});

test('el contorno conserva contraste incluso si el relleno coincide con la superficie', () => {
  for (const dark of ['#000000', '#24283b', '#0000ff', '#757575']) assert.equal(accentOutline(dark), '#fff');
  for (const light of ['#ffffff', '#f4f4f4', '#7aa2f7', '#767676']) assert.equal(accentOutline(light), '#000');
});
