import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { formatHoverLabel } from '../apps/electrophysics-3d/src/engine/hoverLabels.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('v7.0 M4: formatHoverLabel translates raw internal mesh names into engineering CAD labels', () => {
  const sock = formatHoverLabel('logic-socket-cavity', 'logic');
  assert.equal(sock.name, 'IC Socket Carrier Bay');
  assert.match(sock.detail, /FR-4/);

  const bb = formatHoverLabel('breadboard body', 'board');
  assert.equal(bb.name, 'Solderless Breadboard (400-Tie)');

  const d13 = formatHoverLabel('uno-pin-UNO_D13', 'board');
  assert.equal(d13.name, 'Arduino Pin D13 (PB5)');
  assert.match(d13.detail, /Onboard LED/);

  const a0 = formatHoverLabel('uno-pin-UNO_A0', 'board');
  assert.equal(a0.name, 'Arduino Pin A0');
  assert.match(a0.detail, /ADC/);

  const r1 = formatHoverLabel('board-comp-r1', 'board');
  assert.equal(r1.name, 'Component R1');
});

test('v7.0 M4: world.ts uses formatHoverLabel and studioEnv.ts provides dual-scale workbench grid & 2048px key shadows', () => {
  const worldSrc = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'world.ts'), 'utf8');
  const studioSrc = fs.readFileSync(
    path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'engine', 'studioEnv.ts'),
    'utf8'
  );
  assert.ok(worldSrc.includes('formatHoverLabel('), 'world.ts pickHover must route through formatHoverLabel');
  assert.ok(studioSrc.includes('gridMajor') && studioSrc.includes('gridMinor'), 'studioEnv must render dual-scale grid');
  assert.ok(studioSrc.includes('2048, 2048'), 'studioEnv key shadow map should be 2048x2048');
});