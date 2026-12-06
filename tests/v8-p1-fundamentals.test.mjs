import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('v8.0 Phase 1: pbrTextures removes mirrored LETTERS PCB text and world.ts clears stale telemetry on workspace switch', () => {
  const pbr = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'bays', 'pbrTextures.ts'), 'utf8');
  const world = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'world.ts'), 'utf8');
  const roadmap = fs.readFileSync(path.join(repoRoot, 'docs', 'V8_INDEPENDENT_EDA_ROADMAP.md'), 'utf8');

  assert.ok(!pbr.includes('LETTERS[Math.floor'), 'mirrored LETTERS glyph must be replaced by symmetric fiducial');
  assert.ok(world.includes('clearLiveTelemetry()'), 'world.ts must clear stale live telemetry on workspace change');
  assert.ok(roadmap.includes('Phase 1') && roadmap.includes('Phase 5'), 'v8.0 roadmap must be tracked in docs/');
});