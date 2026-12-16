import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  agentSetting, channelSetting, groupSettings, matchesSetting, sectionAlerts,
  sectionForSetting, settingsNotices, SETTINGS_PAGES, SETTINGS_SECTIONS,
} from '../src/lib/settings.ts';

const search = (query: string) => SETTINGS_PAGES.filter((entry) => matchesSetting(query, entry)).map((entry) => entry.kind);

test('el índice agrupa páginas, bots y canales en secciones fijas y sin duplicados', () => {
  const groups = groupSettings([...SETTINGS_PAGES, channelSetting('equipo'), agentSetting('Atlas')]);
  assert.deepEqual(groups.map(({ section }) => section), [...SETTINGS_SECTIONS]);
  assert.deepEqual(groups.find(({ section }) => section === 'Canales')?.items.map((item) => item.label), ['#equipo']);
  assert.ok(groups.find(({ section }) => section === 'Bots y permisos')?.items.some((item) => item.label === 'Atlas'));
  assert.equal(new Set(search('')).size, SETTINGS_PAGES.length);
  assert.deepEqual(search('  '), search(''));
});

test('los destinos que llegan de fuera activan su sección sin sustituir el destino', () => {
  for (const page of SETTINGS_PAGES) assert.equal(sectionForSetting(page.kind), page.section);
  assert.equal(sectionForSetting('agent'), 'Bots y permisos');
  assert.equal(sectionForSetting('channel'), 'Canales');
  assert.equal(sectionForSetting('settings'), undefined);
  assert.deepEqual(search('primer arranque'), ['onboarding']);
  assert.deepEqual(search('modelos auxiliares'), ['aux-models']);
});

test('los avisos de fila se reflejan en su sección aunque se filtre la lista', () => {
  const notices = settingsNotices({ proposals: 1, lowDisk: true, gatewayError: true });
  const groups = groupSettings(SETTINGS_PAGES.map((page) => ({ ...page, notice: notices[page.kind] })));
  const alerts = (name: string) => sectionAlerts(groups.find(({ section }) => section === name)?.items ?? []);
  assert.deepEqual(alerts('General'), ['1 propuesta pendiente']);
  assert.deepEqual(alerts('Pasarelas'), ['Error en una pasarela']);
  assert.deepEqual(alerts('Avanzado'), ['Queda poco disco']);
  assert.deepEqual(alerts('Canales'), []);
  assert.equal(settingsNotices({ proposals: 2, lowDisk: false, gatewayError: false }).user, '2 propuestas pendientes');
  assert.equal(settingsNotices({ proposals: 0, lowDisk: false, gatewayError: false }).user, undefined);
});

test('buscar ajustes combina sección, título y palabras clave sin tildes', () => {
  assert.deepEqual(search('  AUTOMATICO   compactacion '), ['compaction']);
  assert.deepEqual(search('seguridad contrasenas'), ['vault']);
  assert.deepEqual(search('motores'), ['aux-models', 'models', 'usage']);
  assert.deepEqual(search('auxiliares titulos'), ['aux-models']);
  assert.deepEqual(search('nada_que_coincida'), []);
});

test('la búsqueda encuentra los editores dinámicos por los nombres de sus controles', () => {
  const entries = [channelSetting('proyecto'), channelSetting(), agentSetting('Atlas'), agentSetting()];
  const labels = (query: string) => entries.filter((entry) => matchesSetting(query, entry)).map((entry) => entry.label);
  assert.deepEqual(labels('carpeta de trabajo'), ['#proyecto', 'Nuevo canal']);
  assert.deepEqual(labels('proyecto respuestas encadenadas'), ['#proyecto']);
  assert.deepEqual(labels('esfuerzo de razonamiento'), ['Atlas', 'Nuevo agente']);
  assert.deepEqual(labels('Atlas directorio de trabajo'), ['Atlas']);
  assert.deepEqual(labels('historial'), ['Atlas']);
});
