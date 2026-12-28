import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { resolveConfig } from 'vite';

test('la compilación rechaza una salida enlazada antes de vaciarla', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'omabot-salida-'));
  try {
    const target = path.join(dir, 'ajena');
    const link = path.join(dir, 'dist-web');
    await mkdir(target);
    await writeFile(path.join(target, 'testigo.txt'), 'conservar');
    await symlink(target, link);
    const configFile = path.resolve('vite.config.ts');
    const resolve = (outDir: string) => resolveConfig({ configFile, build: { outDir }, logLevel: 'silent' }, 'build');
    await assert.rejects(resolve(link), /no es una carpeta normal/);
    assert.equal(await readFile(path.join(target, 'testigo.txt'), 'utf8'), 'conservar');
    await resolve(target);
    await resolve(path.join(dir, 'nueva'));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
