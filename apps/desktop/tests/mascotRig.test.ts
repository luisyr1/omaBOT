import assert from 'node:assert/strict';
import { test } from 'node:test';

import { BORED_S, MascotRig, restPose, rubber, temperOf, type Pose } from '../src/lib/mascotRig.ts';
import type { BotState } from '../src/lib/types.ts';

const STATES: BotState[] = [
  'idle', 'listening', 'thinking', 'working', 'waiting_approval', 'blocked', 'error', 'celebrating', 'sleeping', 'patrolling',
];
const FPS = 24;

/** Un cuerpo con su reloj: `run(s)` lo avanza y avisa de cada fotograma. */
function body(seed = 1, state: BotState = 'idle', quiet = false) {
  const rig = new MascotRig(seed, state, quiet);
  let n = 0;
  rig.step(0);
  const run = (seconds: number, each: (p: Pose) => void = () => {}) => {
    for (let i = 0; i < seconds * FPS; i++) {
      rig.step(++n / FPS);
      each(rig.pose);
    }
  };
  return { rig, run };
}

test('cambiar de estado no da saltos: cada parte sale de donde estaba', () => {
  for (const from of STATES) {
    for (const to of STATES) {
      const { rig, run } = body(7, from);
      run(2.3);
      const before = { ...rig.pose };
      rig.setState(to);
      assert.deepEqual(rig.pose, before, 'el cambio, por sí solo, no mueve nada');
      run(1 / FPS);
      assert.ok(Math.abs(rig.pose.stretch - before.stretch) < 0.2 && Math.abs(rig.pose.lean - before.lean) < 12, `${from} → ${to}`);
    }
  }
});

test('horas en cualquier estado: ni se dispara ni atraviesa el suelo', () => {
  for (const state of STATES) {
    for (const seed of [1, 2, 3, 4]) {
      const { run } = body(seed, state);
      run(120, (p) => {
        for (const [k, v] of Object.entries(p)) assert.ok(Number.isFinite(v) && Math.abs(v) < 60, `${state} ${k}: ${v}`);
        assert.ok(p.y <= 0);
      });
    }
  }
});

test('misma semilla, misma vida; semillas distintas, a su aire', () => {
  const trace = (seed: number) => {
    const out: string[] = [];
    body(seed).run(20, (p) => out.push(p.ex.toFixed(2) + p.blink.toFixed(1)));
    return out.join();
  };
  assert.equal(trace(5), trace(5));
  assert.notEqual(trace(5), trace(6));
  assert.equal(new Set(Array.from({ length: 40 }, (_, i) => temperOf(i).name)).size, 4, 'salen los cuatro caracteres');
});

test('tras una pausa sigue donde estaba, sin recuperar el tiempo perdido', () => {
  const { rig, run } = body();
  run(3);
  const before = { ...rig.pose };
  rig.pause();
  rig.step(9000);
  assert.deepEqual(rig.pose, before);
});

test('se agacha, salta y al caer se aplasta', () => {
  const { rig, run } = body(1, 'idle', true);
  let [crouch, height, squash] = [0, 0, 0];
  rig.jump(12);
  run(0.13, (p) => (crouch = Math.min(crouch, p.stretch)));
  run(0.36, (p) => (height = Math.min(height, p.y)));
  run(0.3, (p) => (squash = Math.min(squash, p.stretch)));
  assert.ok(crouch < -0.03, `anticipación ${crouch}`);
  assert.ok(height < -7, `altura ${height}`);
  assert.ok(squash < -0.04, `remate ${squash}`);
  assert.equal(Math.round(rig.pose.y), 0);
});

test('cogida se estira hacia la mano con tope, y al soltarla vuelve a su sitio', () => {
  const { rig, run } = body(1, 'idle', true);
  rig.drag([500, -500]);
  run(1);
  assert.ok(rig.lively);
  assert.ok(rig.pose.x > 10 && rig.pose.y < -10 && rig.pose.stretch > 0.2);
  assert.ok(rig.pose.x < 40 && rig.pose.y > -40, 'no se va detrás');
  assert.ok(rubber(1e6, 62) < 62);
  rig.drag(undefined);
  run(4);
  assert.ok(rig.settled, 'asentada: puede soltar el reloj');
  const rest = restPose('idle', rig.temper);
  assert.ok(Math.abs(rig.pose.x - rest.x) < 0.1 && Math.abs(rig.pose.stretch - rest.stretch) < 0.01);
});

test('agitarla la marea y pulsarla demasiado la harta; las dos se pasan', () => {
  const { rig, run } = body();
  for (let i = 0; i < 14; i++) {
    rig.drag([i % 2 ? 40 : -40, 0]);
    run(0.08);
  }
  rig.drag(undefined);
  assert.ok(rig.dizzy);
  run(4);
  assert.ok(!rig.dizzy && rig.pose.dizzy === 0);

  for (let i = 0; i < 4; i++) {
    rig.press(true);
    run(0.15);
    rig.press(false);
    run(0.15);
  }
  assert.ok(rig.pose.browTilt > 0.3, 'frunce el ceño');
  run(6);
  assert.ok(rig.pose.browTilt < 0.2);
});

test('si nadie la mira da cabezadas, y al volver se espabila; trabajando, nunca', () => {
  const { rig, run } = body();
  run(BORED_S + 1);
  assert.ok(rig.drowsy);
  rig.gaze(2, 0);
  assert.ok(!rig.drowsy);
  const busy = body(1, 'working');
  busy.run(BORED_S + 1);
  assert.ok(!busy.rig.drowsy);
});

test('una quieta cambia de postura con el estado y se asienta', () => {
  const { rig, run } = body(3, 'idle', true);
  assert.ok(rig.settled);
  assert.equal(rig.setState('sleeping'), true);
  assert.equal(rig.setState('sleeping'), false);
  assert.ok(!rig.settled);
  run(4);
  assert.ok(rig.settled);
  assert.ok(rig.pose.shut > 0.95);
});
