import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  missingSuccessor, removeAgent, reportRemovalFailure, reportSaveFailure, teamWithout, type SaveFailure,
} from '../src/lib/agentSave.ts';
import type { Bot } from '../src/lib/types.ts';

function report(f: Partial<SaveFailure>) {
  const seen: { editor: string[]; anywhere: string[] } = { editor: [], anywhere: [] };
  reportSaveFailure(
    { gone: false, creating: false, name: 'Kiko', err: new Error('sin conexión'), ...f },
    { editor: (t) => seen.editor.push(t), anywhere: (t) => seen.anywhere.push(t) },
  );
  return seen;
}

test('con el editor abierto, el error sale solo en él', () => {
  assert.deepEqual(report({}), { editor: ['Error: sin conexión'], anywhere: [] });
});

test('con el editor cerrado, sale fuera, dice de quién es y que puede haber una parte guardada', () => {
  const { editor, anywhere } = report({ gone: true });
  assert.deepEqual(editor, []);
  assert.equal(anywhere.length, 1);
  assert.match(anywhere[0], /guardar a «Kiko»/);
  assert.match(anywhere[0], /una parte sí se haya guardado/);
});

test('el aviso de fuera no copia nada del error', () => {
  const err = new Error('no se pudo escribir /ruta/ficticia/SOUL.md: clave=valor-ficticio-123');
  for (const creating of [false, true]) {
    const { anywhere } = report({ gone: true, creating, err });
    assert.equal(anywhere.length, 1);
    assert.doesNotMatch(anywhere[0], /ruta|ficticia|SOUL|clave|valor|123|Error/);
  }
});

test('al crear, avisa de que el agente puede existir ya', () => {
  const { editor, anywhere } = report({ gone: true, creating: true });
  assert.deepEqual(editor, []);
  assert.match(anywhere[0], /crear a «Kiko»/);
  assert.match(anywhere[0], /Puede que ya esté en el equipo/);
});

const bot = (id: string, is_front = false) => ({ id, name: id, is_front }) as Bot;
const [ANA, KIKO, LUA] = [bot('ana', true), bot('kiko'), bot('lua')];

/** Retira a Kiko contra un daemon ficticio y cuenta las lecturas de la lista. */
async function removal(daemon: { err?: unknown; connected?: boolean; bots?: Bot[] }) {
  let reads = 0;
  const result = await removeAgent(KIKO.id, {
    remove: async () => {
      if (daemon.err) throw daemon.err;
    },
    connected: () => daemon.connected ?? true,
    listBots: async () => {
      reads += 1;
      if (!daemon.bots) throw new Error('lectura fallida');
      return daemon.bots;
    },
  });
  return { result, reads };
}

test('con el acuse de la retirada no hace falta leer la lista', async () => {
  assert.deepEqual(await removal({}), { result: { kind: 'removed' }, reads: 0 });
});

test('si la retirada falla pero el agente ya no está en el daemon, se da por retirado', async () => {
  const { result } = await removal({ err: 'no existe el bot kiko', bots: [ANA, LUA] });
  assert.deepEqual(result, { kind: 'removed', bots: [ANA, LUA] });
});

test('si sigue en el daemon o no se puede comprobar, la retirada ha fallado con su error', async () => {
  const err = new Error('ocupado');
  assert.deepEqual(await removal({ err, bots: [ANA, KIKO] }), { result: { kind: 'failed', err }, reads: 1 });
  assert.deepEqual(await removal({ err }), { result: { kind: 'failed', err }, reads: 1 });
  assert.deepEqual(await removal({ err, connected: false, bots: [ANA] }), { result: { kind: 'failed', err }, reads: 0 });
});

test('al quitarlo de la lista solo cambia el principal que diga el daemon', () => {
  const kept = teamWithout('kiko', [ANA, KIKO, LUA], [ANA, LUA]);
  assert.equal(kept.length, 2);
  assert.ok(kept[0] === ANA && kept[1] === LUA, 'las fichas sin cambios se conservan');
  assert.deepEqual(teamWithout('ana', [ANA, KIKO, LUA], [KIKO, bot('lua', true)]), [KIKO, bot('lua', true)]);
});

test('retirar al principal exige un sucesor que siga en el equipo', () => {
  assert.equal(missingSuccessor(true, '', [KIKO]), true);
  assert.equal(missingSuccessor(true, 'lua', [KIKO]), true);
  assert.equal(missingSuccessor(true, 'kiko', [KIKO]), false);
  assert.equal(missingSuccessor(false, '', []), false);
});

test('el fallo al retirar dice qué hacer y, fuera de la ficha, no copia el error', () => {
  const told = (gone: boolean, connected: boolean) => {
    const seen: { editor: string[]; anywhere: string[] } = { editor: [], anywhere: [] };
    reportRemovalFailure(
      { gone, connected, name: 'Kiko', err: 'clave=valor-ficticio-123' },
      { editor: (t) => seen.editor.push(t), anywhere: (t) => seen.anywhere.push(t) },
    );
    return seen;
  };
  const refused = told(false, true);
  assert.deepEqual(refused.anywhere, []);
  assert.match(refused.editor[0], /retirar a «Kiko».*Vuelve a intentarlo.*valor-ficticio-123/);
  const cut = told(false, false);
  assert.deepEqual(cut.anywhere, []);
  assert.match(cut.editor[0], /Se cortó la conexión.*«Kiko».*Al reconectar/);
  for (const connected of [false, true]) {
    const away = told(true, connected);
    assert.deepEqual(away.editor, []);
    assert.equal(away.anywhere.length, 1);
    assert.match(away.anywhere[0], /«Kiko».*Comprueba si sigue en el equipo/);
    assert.doesNotMatch(away.anywhere[0], /clave|valor|123/);
  }
});
