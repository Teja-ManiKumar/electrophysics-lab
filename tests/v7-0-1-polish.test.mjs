import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const src = (...parts) => fs.readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', ...parts), 'utf8');

test('v7.0.1: App root removes legacy TOOLBAR_H paddingTop and only keeps refusal projectStatus pinned', () => {
  const app = src('App.tsx');
  assert.ok(!app.includes('paddingTop: TOOLBAR_H'), 'App root must not retain legacy paddingTop: TOOLBAR_H');
  assert.ok(app.includes("height: '100vh'"), 'App root must fill 100vh so footer stays pinned on screen');
  assert.ok(
    app.includes("state.projectStatus?.kind === 'refused'"),
    'Top menu bar must only pin durable projectStatus messages on fail-closed refusals'
  );
});

test('v7.0.1: BottomDock pins sticky header above scrollable body and SoC Inspector uses high-contrast text', () => {
  const dock = src('ui', 'cad', 'BottomDock.tsx');
  const insp = src('ui', 'InspectorPanels.tsx');
  const mats = src('bays', 'materials.ts');
  assert.ok(dock.includes('data-testid="bottom-dock-header"'), 'BottomDock must have sticky header container');
  assert.ok(dock.includes('data-testid="bottom-dock-body"'), 'BottomDock must isolate scroll inside body');
  assert.ok(insp.includes("color: '#e2e8f0'"), 'SoC tile drill-down prompt must use light high-contrast text');
  assert.ok(mats.includes('roughness: 0.46'), 'SoC aluminum IHS roughness should be tuned to avoid bloom glare');
});