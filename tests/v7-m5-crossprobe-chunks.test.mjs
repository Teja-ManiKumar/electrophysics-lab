import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('v7.0 M5: vite.config.ts splits Three.js, React, and physics/quantum engines via manualChunks', () => {
  const cfg = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'vite.config.ts'), 'utf8');
  assert.ok(cfg.includes('manualChunks'), 'vite.config.ts must define manualChunks');
  assert.ok(cfg.includes("'vendor-three'"), 'must split Three.js into vendor-three');
  assert.ok(cfg.includes("'vendor-react'"), 'must split React into vendor-react');
  assert.ok(cfg.includes("'engine-physics'"), 'must split physics-engine');
});

test('v7.0 M5: Schematic <-> 3D cross-probing is wired across BoardStudio, App, and BayBoard', () => {
  const bs = fs.readFileSync(
    path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'BoardStudio.tsx'),
    'utf8'
  );
  const app = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'App.tsx'), 'utf8');
  const bay = fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'bays', 'bayBoard.ts'), 'utf8');

  assert.ok(bs.includes('ep:board-cross-probe'), 'BoardStudio must emit ep:board-cross-probe');
  assert.ok(app.includes('ep:board-cross-probe'), 'App must listen for ep:board-cross-probe');
  assert.ok(bay.includes('highlightComponent('), 'BayBoard must implement highlightComponent');
});