import assert from 'node:assert/strict';
import { test } from 'node:test';
import { versionWarning } from '../src/lib/version-warning.ts';

test('avisa solo cuando se conocen dos versiones distintas', () => {
  assert.equal(versionWarning('1.2.0', undefined), null);
  assert.equal(versionWarning('1.2.0', '1.2.0'), null);
  assert.match(versionWarning('1.2.0', '1.1.0') ?? '', /1\.2\.0.*1\.1\.0.*reinicia/);
});
