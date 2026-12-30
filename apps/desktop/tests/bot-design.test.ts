import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { allowDesign, asAsked, canDesign, designerBot, designerSpec, designerTemplate, designNote, firstWords, outsideText } from '../src/lib/bot-design.ts';
import type { Bot, BotTemplate } from '../src/lib/types.ts';

const src = new URL('../src/', import.meta.url);
const root = new URL('../../../', import.meta.url);
const bot = (extra: Partial<Bot>) => ({ id: 'b', name: 'Tilo', engine: 'default', mascot_seed: 1, created_at_ms: 0, capabilities: [], ...extra }) as Bot;
const template: BotTemplate = {
  id: 'dr-cascaron', name: 'Nombre de prueba', group: 'team', blurb: '', soul: 'Alma', instructions: 'Reglas', capabilities: ['dev'],
  mascot: { kind: 'alubia', material: 'mixto', color: '#ffce63' },
};

test('el nombre del diseñador solo está en su plantilla', () => {
  const name = /^name = "(.+)"$/m.exec(readFileSync(new URL('prompts/templates/dr-cascaron/template.toml', root), 'utf8'))![1];
  for (const file of readdirSync(src, { recursive: true, encoding: 'utf8' }).filter((path) => /\.(svelte|ts|json)$/.test(path))) {
    assert.ok(!readFileSync(new URL(file, src), 'utf8').includes(name), file);
  }
});

test('se da de alta con lo de su plantilla, sin saludo y pudiendo solo proponer', () => {
  assert.equal(designerTemplate([{ ...template, id: 'writer' }, template]), template);
  const spec = designerSpec(template, [bot({ name: 'nombre de prueba' })]);
  assert.deepEqual(spec.capabilities, ['bot_design'], 'ni siquiera lo que sugiera la plantilla');
  assert.deepEqual([spec.name, spec.template, spec.is_front, spec.skip_welcome, spec.soul], ['Nombre de prueba 2', 'dr-cascaron', false, true, 'Alma']);
  assert.equal(designerSpec(template, []).name, template.name);
});

test('dejarle proponer no le quita ni le cambia nada más', () => {
  const old = bot({ template: 'dr-cascaron', name: 'Huevo', capabilities: ['memory'], model: 'uno', workdir: '/ejemplo', is_front: true });
  const spec = allowDesign(old);
  assert.deepEqual(spec.capabilities, ['memory', 'bot_design']);
  assert.deepEqual([spec.name, spec.model, spec.workdir, spec.is_front, spec.keep_mascot], ['Huevo', 'uno', '/ejemplo', true, true]);
  assert.ok(!('soul' in spec) && !('instructions' in spec));
});

test('entre varios se elige el que ya puede proponer', () => {
  const able = bot({ id: '2', template: 'dr-cascaron', capabilities: ['bot_design'] });
  const team = [bot({ id: '0', capabilities: ['bot_design'] }), bot({ id: '1', template: 'dr-cascaron' }), able];
  assert.equal(designerBot(team), able);
  assert.equal(designerBot(team.slice(0, 1)), undefined, 'otro con ese permiso no es él');
  assert.equal(canDesign(team[1]), false);
});

test('las primeras palabras llevan la frase que ya se había escrito', () => {
  assert.equal(firstWords('  '), 'Quiero crear un agente nuevo.');
  assert.equal(firstWords(' que haga menús '), 'Quiero un agente nuevo: que haga menús');
});

test('lo leído de fuera se cuenta aunque no se conozca', () => {
  assert.equal(outsideText(['web']), 'páginas de internet');
  assert.equal(outsideText(['web', 'private']), 'páginas de internet y datos privados tuyos');
  assert.equal(outsideText(['constructor', 'otro']), 'contenido de fuera');
});

test('distingue el agente pedido de uno que ya se había creado con otros datos', () => {
  const spec = { name: 'Tilo', is_front: false, engine: 'default', capabilities: ['web', 'memory'], soul: 'Alma ' };
  assert.ok(asAsked(bot({ capabilities: ['memory', 'web'], soul: 'Alma' }), spec));
  assert.ok(!asAsked(bot({ capabilities: ['memory'], soul: 'Alma' }), spec));
  assert.ok(!asAsked(bot({ capabilities: ['memory', 'web'], soul: 'Otra' }), spec));
});

test('solo promete que no puede crear agentes si es verdad', () => {
  for (const capabilities of [undefined, [], ['memory', 'dev', 'worker']]) assert.match(designNote({ capabilities }), /No podrá crearlo ni darle permisos/);
  assert.match(designNote(undefined), /No podrá crearlo/);
  const boss = designNote({ capabilities: ['coordination'] });
  assert.doesNotMatch(boss, /No podrá/);
  assert.match(boss, /Ya podía crear agentes por su cuenta y eso no cambia/);
});
