// Reglas de revisión del bot revisor (#412), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { addRuleSet, removeRuleSet, ruleSetBlock, ruleSetVersion } from '../src/lib/reviewrules.ts';
import type { ReviewRuleSet } from '../src/lib/types.ts';

const set = (id: string, version: number, text: string): ReviewRuleSet => ({ id, name: id, blurb: '', version, text });
const seguridad = set('seguridad', 1, '## Reglas de revisión: Seguridad\n\n- Sin secretos.');
const rust = set('rust-estricto', 1, '## Reglas de revisión: Rust estricto\n\n- Sin unwrap.');
const base = 'Revisas cambios con ojo crítico.\n- Nunca apruebas.\n';

test('meter, ver la versión y quitar deja el texto como estaba', () => {
  const one = addRuleSet(base, seguridad);
  assert.equal(
    one,
    'Revisas cambios con ojo crítico.\n- Nunca apruebas.\n\n<!-- omabot-review-rules: seguridad v1 -->\n## Reglas de revisión: Seguridad\n\n- Sin secretos.\n<!-- /omabot-review-rules: seguridad -->\n',
  );
  assert.equal(ruleSetVersion(one, 'seguridad'), 1);
  assert.equal(ruleSetVersion(one, 'rust-estricto'), null);
  const two = addRuleSet(one, rust);
  assert.equal(ruleSetVersion(two, 'rust-estricto'), 1);
  // Quitar uno no toca el otro ni lo que escribió la persona.
  const back = removeRuleSet(two, 'seguridad');
  assert.ok(back.startsWith(base.trimEnd() + '\n\n<!-- omabot-review-rules: rust-estricto v1 -->'), back);
  assert.ok(!back.includes('Sin secretos'));
  assert.equal(removeRuleSet(removeRuleSet(two, 'rust-estricto'), 'seguridad'), base);
  // Quitar lo que no está no cambia nada.
  assert.equal(removeRuleSet(base, 'seguridad'), base);
});

test('una versión nueva sustituye a la vieja en su sitio', () => {
  const old = addRuleSet(addRuleSet(base, seguridad), rust);
  const v2 = set('seguridad', 2, '## Reglas de revisión: Seguridad\n\n- Sin secretos ni tokens.');
  const updated = addRuleSet(old, v2);
  assert.equal(ruleSetVersion(updated, 'seguridad'), 2);
  assert.equal(updated.match(/omabot-review-rules: seguridad v/g)?.length, 1);
  // Sigue antes que el de Rust, donde estaba.
  assert.ok(updated.indexOf('Sin secretos ni tokens') < updated.indexOf('Sin unwrap'));
});

test('en un AGENTS.md vacío, solo el bloque', () => {
  assert.equal(addRuleSet('', rust), `${ruleSetBlock(rust)}\n`);
  assert.equal(removeRuleSet(addRuleSet('', rust), 'rust-estricto'), '');
  // Un bloque sin su marca de cierre no se toca.
  const broken = '<!-- omabot-review-rules: seguridad v1 -->\nalgo';
  assert.equal(ruleSetVersion(broken, 'seguridad'), null);
  assert.equal(removeRuleSet(broken, 'seguridad'), broken);
});
