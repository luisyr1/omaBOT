import assert from 'node:assert/strict';
import test from 'node:test';

import { engineRecheckSummary, engineSetupHint, keyringSaveError } from '../src/lib/onboarding.ts';
import { footerStatus, type FooterInput } from '../src/lib/footer-status.ts';
import type { EngineEntry } from '../src/lib/types.ts';

const engine = (id: string, state: EngineEntry['status']['state'], extra: Partial<EngineEntry> = {}): EngineEntry => ({
  id,
  display_name: id === 'ollama' ? 'Ollama' : 'Claude Code',
  kind: id === 'ollama' ? 'api' : 'cli',
  available: state !== 'not_installed',
  status: { state },
  models: [],
  needs_api_key: false,
  has_api_key: false,
  ...extra,
});

test('la bienvenida explica cómo resolver los estados habituales de un motor', () => {
  assert.match(engineSetupHint(engine('claude', 'not_installed', {
    install: { action: 'install', method: 'npm', command: 'npm install -g @anthropic-ai/claude-code' },
  })), /copia este comando.*terminal.*Volver a comprobar/);
  assert.match(engineSetupHint(engine('claude', 'needs_login')), /Inicia sesión.*vuelve a comprobar/);
  assert.match(engineSetupHint(engine('grok', 'unchecked', { available: true })), /no puede confirmar la sesión/);

  const ollama = engine('ollama', 'ready');
  assert.match(engineRecheckSummary([], [ollama]), /disponible, pero falta un modelo/);
  assert.match(engineSetupHint({ ...ollama, status: { state: 'broken', detail: 'No responde' } }), /No responde/);
  assert.match(engineSetupHint(engine('claude', 'broken')), /Revisa su configuración y vuelve a comprobar/);
});

test('los errores de primer arranque Linux dan pasos concretos para el llavero', () => {
  const unavailable = keyringSaveError('no_provider');
  assert.match(unavailable, /Si ya tienes un proveedor.*actívalo en tu sesión gráfica/);
  assert.match(unavailable, /Omarchy \(Arch\).*pacman/);
  assert.match(unavailable, /Ubuntu.*apt install/);
  assert.match(keyringSaveError('no_dbus'), /Cierra la sesión gráfica y vuelve a entrar/);
  assert.match(keyringSaveError('locked'), /Desbloquea la colección/);
});

test('la desconexión del daemon indica que se reintentará y conserva el detalle para diagnóstico', () => {
  const input: FooterInput = {
    connection: { state: 'disconnected', socket: 'omabotd.sock', error: 'conexión rechazada', retry_in_ms: 2_000 },
    attention: [], gateways: [], gatewaysKnown: false, states: [], openTasks: 0,
  };
  const status = footerStatus(input);
  assert.equal(status.text, 'Sin conexión · reintento en 2 s');
  assert.match(status.title, /Comprueba que la aplicación esté abierta/);
  assert.match(status.title, /conexión rechazada/);
  assert.match(status.title, /omabotd\.sock/);
});
