import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { test } from 'node:test';
import { COMPLEMENTS } from '../src/lib/complements.ts';
import { findPacks, packDiff, PACKS, relatedComplements, vetPack, type PackDocument } from '../src/lib/packs.ts';
import { removalUntouched } from '../src/lib/sharing.ts';

const pack = (id: string) => PACKS.find((p) => p.id === id)!;
const ids = (query: string) => findPacks(query).map((p) => p.id);

test('las tareas realistas encuentran su paquete con el buscador de complementos', () => {
  assert.deepEqual(ids('Preparar mi mañana'), ['morning']);
  assert.deepEqual(ids('Lanzar una campaña'), ['campaign']);
  assert.deepEqual(ids('correo'), ['morning']);
  assert.deepEqual(ids('revisar un PR'), []);
  assert.deepEqual(ids(''), ['morning', 'campaign']);
});

test('los paquetes componen plantillas del catálogo sin capacidades ni rutinas', () => {
  for (const p of PACKS) {
    const doc = p.document;
    assert.equal(doc.version, 1, p.id);
    assert.match(doc.team ?? '', /^[a-z0-9-]+$/, p.id);
    assert.notEqual(doc.team, 'general');
    assert.deepEqual(vetPack(doc), [], p.id);
    const names = doc.bots.map((b) => b.name.toLowerCase());
    assert.equal(new Set(names).size, names.length, p.id);
    for (const bot of doc.bots) {
      assert.equal(bot.engine, 'default');
      assert.ok(existsSync(new URL(`../../../prompts/templates/${bot.template}/template.toml`, import.meta.url)), bot.template);
    }
    for (const skill of doc.skills ?? []) assert.match(skill.name, /^[a-z0-9]+(-[a-z0-9]+)*$/);
    assert.ok(p.trials.length >= 1);
    for (const trial of p.trials) assert.ok(doc.bots.some((b) => b.name === trial.bot), trial.bot);
  }
});

test('los ensayos de campaña cubren creatividad, contactos y métricas por separado', () => {
  assert.deepEqual(pack('campaign').trials.map((t) => t.bot), ['Campañas y redes', 'Contactos y CRM', 'Métricas y SEO']);
});

test('las conexiones sugeridas son fichas del buscador, con Gmail y Outlook al mismo nivel', () => {
  const morning = relatedComplements(pack('morning'));
  assert.deepEqual(morning.map((c) => c.id), ['gmail', 'outlook', 'calendar', 'google-calendar']);
  assert.ok(morning.every((c) => COMPLEMENTS.includes(c)));
  const [gmail, outlook] = morning;
  assert.equal(gmail.category, outlook.category);
  assert.equal(gmail.route, outlook.route);
  assert.ok(gmail.target.type === 'pending' && outlook.target.type === 'pending');
  assert.deepEqual(gmail.target.demo, outlook.target.demo);
  const googleCalendar = morning.find((c) => c.id === 'google-calendar');
  assert.ok(googleCalendar?.target.type === 'google');
  for (const p of PACKS) assert.equal(relatedComplements(p).length, p.complements.length, p.id);
});

test('un paquete manipulado o con una capacidad desconocida no se ofrece para instalar', () => {
  const base = pack('morning').document;
  const tampered = (change: (doc: PackDocument) => void) => {
    const doc = structuredClone(base) as PackDocument;
    change(doc);
    return vetPack(doc);
  };
  assert.equal(tampered((d) => { d.bots[0].capabilities = ['dev']; }).length, 1);
  assert.equal(tampered((d) => { d.bots[0].capabilities = ['capacidad-inventada']; }).length, 1);
  assert.equal(tampered((d) => { d.bots[0].routines = [{}]; }).length, 1);
  assert.equal(tampered((d) => { d.team = 'general'; }).length, 1);
  assert.equal(tampered((d) => { d.version = 2; }).length, 1);
});

test('la diferencia con lo que hay señala colisiones sin afirmar que el paquete esté instalado', () => {
  const campaign = pack('campaign');
  assert.deepEqual(packDiff(campaign, [], []), {
    added: ['Campañas y redes', 'Contactos y CRM', 'Métricas y SEO'], existing: [], channelExists: false,
  });
  const partial = packDiff(campaign, [{ name: 'contactos y crm' }, { name: 'Otro' }], [{ name: 'general' }]);
  assert.deepEqual(partial.existing, ['Contactos y CRM']);
  // Perfil con bots y canal propios que coinciden en nombre: solo colisión, sin dato de procedencia.
  const same = packDiff(campaign, campaign.document.bots, [{ name: 'lanzar-campana' }]);
  assert.deepEqual(same, { added: [], existing: ['Campañas y redes', 'Contactos y CRM', 'Métricas y SEO'], channelExists: true });
  assert.ok(!('installed' in same));
});

test('de una retirada fallida solo se dice que no tocó nada cuando es seguro', () => {
  assert.equal(removalUntouched({ kind: 'daemon', code: 'conflict', message: 'ha cambiado' }), true);
  assert.equal(removalUntouched({ kind: 'transport', message: 'sin conexión con omabotd' }), true, 'no llegó a salir');
  for (const error of [
    { kind: 'daemon', code: 'internal', message: 'fallo a medias' }, { kind: 'transport', message: 'la conexión con omabotd se ha cerrado' },
    { kind: 'transport', message: 'omabotd no responde' }, 'Se ha cerrado la conexión con omaBOT web.', new Error('otro'), null, undefined,
  ]) assert.equal(removalUntouched(error), false, JSON.stringify(error));
});
