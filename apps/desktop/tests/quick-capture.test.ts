import assert from 'node:assert/strict';
import { test } from 'node:test';
import { captureRectangle } from '../src/lib/quick-capture.ts';

test('la selección cubre los píxeles de una imagen sintética en cualquier dirección', () => {
  const expected = { x: 1, y: 2, width: 4, height: 5 };
  assert.deepEqual(captureRectangle(1.2, 2.9, 4.1, 6.1, 8, 8), expected);
  assert.deepEqual(captureRectangle(4.1, 6.1, 1.2, 2.9, 8, 8), expected);
});

test('la selección se limita a los bordes de la imagen', () => {
  assert.deepEqual(captureRectangle(-4, 3, 12, 20, 8, 8), { x: 0, y: 3, width: 8, height: 5 });
});
